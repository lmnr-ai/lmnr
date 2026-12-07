//! In-process query engine. Replaces the Python gRPC query-engine service with
//! native Rust query validation and JSON↔SQL conversion built on `sqlparser`.

pub mod ask;
pub mod schema;
pub mod types;
pub mod validator;

mod json_to_sql;
mod sql_to_json;

use std::sync::Arc;

use anyhow::Result;
use uuid::Uuid;

use crate::{
    access_policy::AccessPolicy,
    ai_search::{
        AiSearch,
        search::{self, SearchWindow},
    },
    env,
};
use ask::AskScores;
use types::QueryStructure;
use validator::QueryValidator;

/// Traces below this confidence are left out of an `ask()` lookup (they read as 0).
const ASK_MIN_CONFIDENCE: f64 = 0.001;

#[derive(Debug, Clone)]
pub enum QueryEngineValidationResult {
    Success {
        validated_query: String,
        /// Allowlisted tables the query reads.
        tables: Vec<String>,
    },
    Error {
        error: String,
    },
}

#[derive(Clone, Default)]
pub struct QueryEngine {
    validator: QueryValidator,
    /// Resolves `ask()` calls; without it they fail validation.
    ai_search: Option<Arc<AiSearch>>,
}

impl QueryEngine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_ai_search(mut self, ai_search: Option<Arc<AiSearch>>) -> Self {
        self.ai_search = ai_search;
        self
    }

    /// `policy` is baked into the rewritten SQL as the `policy` argument of
    /// the `_v1` views, so the validated query carries the caller's
    /// restrictions wherever it is executed (including export jobs).
    pub async fn validate_query(
        &self,
        query: String,
        project_id: Uuid,
        policy: &AccessPolicy,
    ) -> Result<QueryEngineValidationResult> {
        let asks = match self.resolve_asks(&query, project_id).await {
            Ok(asks) => asks,
            Err(error) => return Ok(QueryEngineValidationResult::Error { error }),
        };
        match self.validator.validate_and_secure_query_with_asks(
            &query,
            &project_id.to_string(),
            &policy.to_view_arg(),
            &asks,
        ) {
            Ok(validated) => Ok(QueryEngineValidationResult::Success {
                validated_query: validated.query,
                tables: validated.tables,
            }),
            Err(error) => Ok(QueryEngineValidationResult::Error { error }),
        }
    }

    /// Scores every `ask()` question in `query` against the project. Questions
    /// stay unresolved without AI search, which the rewrite then rejects.
    async fn resolve_asks(&self, query: &str, project_id: Uuid) -> Result<AskScores, String> {
        let questions = ask::collect_questions(query)?;
        let mut asks = AskScores::new();
        let Some(ai) = self.ai_search.as_ref() else {
            return Ok(asks);
        };
        let limit = env::ai_search::ASK_MAX_TRACES.get();
        for question in questions {
            let result = search::search(ai, project_id, &question, SearchWindow::default(), limit)
                .await
                .map_err(|e| {
                    log::error!("ask() search failed: {e:?}");
                    format!("ask('{question}') failed: AI search is unavailable")
                })?;
            let scores = result
                .matches
                .iter()
                .filter(|m| m.confidence >= ASK_MIN_CONFIDENCE)
                .map(|m| (m.trace_id, m.confidence))
                .collect();
            asks.insert(question, scores);
        }
        Ok(asks)
    }

    pub async fn sql_to_json(&self, sql: String) -> Result<QueryStructure> {
        sql_to_json::convert_sql_to_json(&sql).map_err(|e| anyhow::anyhow!(e))
    }

    pub async fn json_to_sql(&self, query_structure: QueryStructure) -> Result<String> {
        json_to_sql::convert_json_to_sql(&query_structure).map_err(|e| anyhow::anyhow!(e))
    }
}

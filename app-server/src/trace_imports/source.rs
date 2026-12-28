//! What a connector to another observability tool implements. Everything a
//! source needs (credentials, project, region) arrives as the import's
//! `credentials` and `config` JSON, which only the source parses.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::{braintrust, langfuse, langsmith, trace::ImportedTrace};

#[derive(thiserror::Error, Debug)]
pub enum SourceError {
    /// The request's `source`, `credentials` or `config` is malformed.
    #[error("{0}")]
    InvalidRequest(String),
    /// The source rejected the credentials or denied access.
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    NotFound(String),
    /// Network failure, a 5xx, or rate limiting that outlasted the retries.
    #[error(transparent)]
    Unavailable(#[from] anyhow::Error),
}

impl SourceError {
    /// The same error again, for each trace of a batch that failed as a
    /// whole. An `Unavailable` keeps only its message.
    pub fn duplicate(&self) -> SourceError {
        let message = self.to_string();
        match self {
            SourceError::InvalidRequest(_) => SourceError::InvalidRequest(message),
            SourceError::Unauthorized(_) => SourceError::Unauthorized(message),
            SourceError::NotFound(_) => SourceError::NotFound(message),
            SourceError::Unavailable(_) => SourceError::Unavailable(anyhow::anyhow!(message)),
        }
    }
}

#[derive(Debug)]
pub struct TracePage {
    /// Root traces, newest first, as the source identifies them.
    pub trace_ids: Vec<String>,
    pub next_cursor: Option<String>,
}

#[async_trait]
pub trait TraceSource: Send + Sync {
    /// Root traces started at or after `since`, when the source can count
    /// them without listing.
    async fn count_traces(&self, since: DateTime<Utc>) -> Result<Option<u64>, SourceError>;

    /// One page of the root traces started at or after `since`.
    async fn list_traces(
        &self,
        since: DateTime<Utc>,
        cursor: Option<String>,
    ) -> Result<TracePage, SourceError>;

    /// Every span of the trace, converted. Its `trace_id` must equal
    /// [`TraceSource::trace_id`] of the same source id. `since` is the
    /// listing's bound, so the trace started at or after it; sources that
    /// search runs by time need it.
    async fn fetch_trace(
        &self,
        source_trace_id: &str,
        since: DateTime<Utc>,
    ) -> Result<ImportedTrace, SourceError>;

    /// [`TraceSource::fetch_trace`] for each id, in the same order. Sources
    /// whose API reads several traces per request override it: some allow
    /// only a few requests a minute.
    async fn fetch_traces(
        &self,
        source_trace_ids: &[String],
        since: DateTime<Utc>,
    ) -> Vec<Result<ImportedTrace, SourceError>> {
        let mut traces = Vec::with_capacity(source_trace_ids.len());
        for source_trace_id in source_trace_ids {
            traces.push(self.fetch_trace(source_trace_id, since).await);
        }
        traces
    }

    /// The Laminar trace id a source trace is stored under. Deterministic, so
    /// re-importing a trace finds the earlier copy.
    fn trace_id(&self, source_trace_id: &str) -> Result<Uuid, SourceError>;
}

/// The connector for `kind`, configured from the import's request.
pub fn build_source(
    kind: &str,
    credentials: &Value,
    config: &Value,
) -> Result<Box<dyn TraceSource>, SourceError> {
    match kind {
        langsmith::SOURCE_KIND => Ok(Box::new(langsmith::build(credentials, config)?)),
        braintrust::SOURCE_KIND => Ok(Box::new(braintrust::build(credentials, config)?)),
        langfuse::SOURCE_KIND => Ok(Box::new(langfuse::build(credentials, config)?)),
        _ => Err(SourceError::InvalidRequest(format!(
            "Unsupported import source: {kind}"
        ))),
    }
}

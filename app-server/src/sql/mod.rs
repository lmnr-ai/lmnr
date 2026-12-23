pub mod ch;
pub mod data_plane;

use bytes::Bytes;
use opentelemetry::{
    KeyValue,
    global::{self, BoxedSpan},
    trace::{Span, Tracer},
};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};
use uuid::Uuid;

use crate::{
    access_policy::AccessPolicy,
    cache::Cache,
    data_plane::get_workspace_deployment,
    db::{DB, workspaces::DeploymentMode},
    env,
    query_engine::{QueryEngine, QueryEngineValidationResult, validator::strip_literals},
};

pub struct ClickhouseReadonlyClient(clickhouse::Client);

/// Where an ad-hoc SQL query originated. Determines whether the per-query
/// `max_memory_usage` ceiling is applied: the trusted internal frontend runs
/// uncapped, while public internet-facing and CLI traffic is capped to protect
/// ClickHouse from OOM-inducing scans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SqlQuerySource {
    /// Trusted internal frontend (`/api/v1/projects/{id}/sql/query`) or other internal use.
    Internal,
    /// Public internet-facing (`/v1/sql/query`), CLI (`/v1/cli/sql/query`) and MCP.
    Public,
}

/// Rows of a query, and the allowlisted tables it read, which the routes put on
/// their `sql.query` audit events.
pub struct SqlQueryOutput {
    pub rows: Vec<Value>,
    pub tables: Vec<String>,
}

#[derive(Debug, thiserror::Error, Deserialize)]
pub enum SqlQueryError {
    ValidationError(String),
    BadResponseError(String),
    InternalError(String),
    /// The deployment cannot serve this query (e.g. Postgres-backed tables not
    /// configured). Our own message, shown verbatim.
    Unavailable(String),
    /// ClickHouse is out of capacity right now (server-wide memory, too many
    /// queries), not the query's fault: a 503 the caller may retry later.
    Overloaded(String),
}

const VERSION_REGEX_RAW: &str = r"\s*\(version\s+\d+(?:\.\d+){0,3}(?:\s+\([^)]*\))?\)$";

// Removes any settings explicitly set in the query.
const SETTING_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\s*SETTINGS\s+[A-Za-z_]*\s*=\s*'(?:[^'\\]|\\.)*'(?:\s*,\s*[A-Za-z_]*\s*=\s*'(?:[^'\\]|\\.)*')*\s*").unwrap()
});
// Removes clickhouse version info from the end of the error message.
const VERSION_REGEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(VERSION_REGEX_RAW).unwrap());

const ERROR_END_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(format!(r"\. \([A-Z_]+\)*{VERSION_REGEX_RAW}").as_str()).unwrap());

impl SqlQueryError {
    fn sanitize_error(&self) -> String {
        match self {
            Self::ValidationError(e) | Self::Unavailable(e) => e.to_string(),
            Self::InternalError(e) => remove_query_from_error_message(e),
            Self::BadResponseError(e) | Self::Overloaded(e) => remove_query_from_error_message(e),
        }
    }
}

impl std::fmt::Display for SqlQueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let prefix = match self {
            Self::ValidationError(_) => "Query validation failed",
            Self::InternalError(_) => "Error executing query",
            Self::BadResponseError(_) | Self::Unavailable(_) | Self::Overloaded(_) => {
                "Error executing query"
            }
        };
        let error_message = format!("{prefix}: {}", self.sanitize_error());
        write!(f, "{}", json!({"error": error_message}))
    }
}

impl ClickhouseReadonlyClient {
    pub fn new(url: String, user: String, password: String) -> Self {
        // Cloud pins `compatibility = 24.6`, which turns `use_skip_indexes_if_final`
        // off, so skip indexes (e.g. the `signal_events.trace_id` bloom filter behind
        // `traces.signal_events`) would never prune a `FINAL` read.
        let mut client = clickhouse::Client::default()
            .with_url(url)
            .with_user(user)
            .with_database("default")
            .with_password(password);
        if env::sql::SKIP_INDEXES_IF_FINAL.get() {
            let exact_mode = if env::sql::SKIP_INDEXES_IF_FINAL_EXACT_MODE.get() {
                "1"
            } else {
                "0"
            };
            client = client
                .with_setting("use_skip_indexes_if_final", "1")
                .with_setting("use_skip_indexes_if_final_exact_mode", exact_mode);
        }

        Self(client)
    }

    /// Every user query reaches ClickHouse through here, as final SQL that
    /// takes values only via server-side `{name:Type}` parameters. The query id
    /// carries the tenant for the row policies boot puts on the read-only user
    /// (`frontend/lib/clickhouse/tenant-policies.ts`): unlike a setting, no SQL can change it.
    pub fn query(&self, project_id: Uuid, sql: &str) -> clickhouse::query::Query {
        self.0
            .query(&escape_bind_markers(sql))
            .with_setting("query_id", tenant_query_id(project_id))
    }

    /// This client, but ClickHouse cancels a query once its future is dropped, for a caller
    /// that drops queries it no longer needs (the SQL-analysis stream). ClickHouse does that
    /// only with BOTH settings, `readonly` above 0 included; `2` still lets the per-query
    /// settings through, `1` would reject them. Not the default: the check probes the client
    /// socket on every progress callback, and actix-web never drops a plain request's handler.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn cancelled_on_drop(&self) -> Self {
        Self(
            self.0
                .clone()
                .with_setting("readonly", "2")
                .with_setting("cancel_http_readonly_queries_on_client_close", "1"),
        )
    }
}

/// The row policies read the tenant back as the first 36 characters of
/// `initialQueryID()`, which parallel replicas inherit from this query.
fn tenant_query_id(project_id: Uuid) -> String {
    format!("{project_id}-{}", Uuid::new_v4())
}

/// The `clickhouse` crate reads every bare `?`, even inside a string literal,
/// as a client-side bind marker; `??` is its escape for a literal `?`.
fn escape_bind_markers(sql: &str) -> String {
    sql.replace('?', "??")
}

/// `policy` is the caller's read restrictions; it is baked into the
/// validated SQL, so it applies wherever the query is routed.
pub async fn execute_sql_query(
    query: String,
    project_id: Uuid,
    parameters: HashMap<String, Value>,
    source: SqlQuerySource,
    policy: AccessPolicy,
    clickhouse_ro: Arc<ClickhouseReadonlyClient>,
    query_engine: Arc<QueryEngine>,
    db: Arc<DB>,
    cache: Arc<Cache>,
) -> Result<Vec<Value>, SqlQueryError> {
    run_sql_query(
        query,
        project_id,
        parameters,
        source,
        policy,
        clickhouse_ro,
        query_engine,
        db,
        cache,
    )
    .await
    .map(|output| output.rows)
}

/// [`execute_sql_query`] that also returns the tables the query read.
pub async fn run_sql_query(
    query: String,
    project_id: Uuid,
    parameters: HashMap<String, Value>,
    source: SqlQuerySource,
    policy: AccessPolicy,
    clickhouse_ro: Arc<ClickhouseReadonlyClient>,
    query_engine: Arc<QueryEngine>,
    db: Arc<DB>,
    cache: Arc<Cache>,
) -> Result<SqlQueryOutput, SqlQueryError> {
    let tracer = global::tracer("app-server");

    let (validated_query, tables) =
        validate_query(query, project_id, &policy, query_engine).await?;

    let data = route_and_run_query(
        &db.pool,
        cache,
        clickhouse_ro,
        project_id,
        validated_query,
        parameters,
        source,
    )
    .await?;

    // Process query response
    let mut processing_span = tracer.start("process_query_response");

    let results: Value = serde_json::from_slice(&data).map_err(|e| {
        log::error!("Failed to parse ClickHouse response as JSON: {}", e);
        processing_span.record_error(&e);
        processing_span.end();
        SqlQueryError::InternalError(e.to_string())
    })?;

    match results {
        Value::Object(mut obj) if obj.contains_key("data") => {
            let data_array = obj.remove("data").unwrap();
            if let Value::Array(arr) = data_array {
                processing_span.end();
                Ok(SqlQueryOutput { rows: arr, tables })
            } else {
                Err(end_processing_span_with_err_msg(
                    &mut processing_span,
                    "Response 'data' field is not an array",
                ))
            }
        }
        Value::Object(_) => Err(end_processing_span_with_err_msg(
            &mut processing_span,
            "Response missing 'data' field",
        )),
        _ => Err(end_processing_span_with_err_msg(
            &mut processing_span,
            "Response is not a JSON object",
        )),
    }
}

fn end_processing_span_with_err_msg(processing_span: &mut BoxedSpan, msg: &str) -> SqlQueryError {
    let msg = msg.to_string();
    processing_span.record_error(&SqlQueryError::InternalError(msg.clone()));
    processing_span.end();
    SqlQueryError::InternalError(msg)
}

fn find_query_start_idx(error_message: &str) -> Option<usize> {
    error_message
        .find("In scope")
        .or(error_message.find("In query"))
        .or(error_message.find("WITH").or(error_message.find("SELECT")))
        .or(error_message.find("AS"))
}

fn remove_query_from_error_message(error_message: &str) -> String {
    let query_start_idx = find_query_start_idx(&error_message);
    let error_code_idx = ERROR_END_REGEX
        .find(&error_message)
        // +2 to skip the dot at the beginning of the error code
        .map(|m| m.start() + 2)
        .unwrap_or(error_message.len());
    // remove the query from the error message
    let error_message = format!(
        "{}{}",
        if let Some(query_start_idx) = query_start_idx {
            &error_message[..query_start_idx]
        } else {
            &error_message[..error_code_idx]
        },
        &error_message[error_code_idx..]
    );
    // Although settings are part of the query, they won't be removed if
    // we fail to locate the query in the first place, so as a safety measure
    // also remove them manually
    let without_settings = SETTING_REGEX.replace_all(&error_message, "").to_string();
    VERSION_REGEX.replace_all(&without_settings, "").to_string()
}

/// The `sql.query` span attribute with literals stripped: they can hold
/// customer data, which must not reach our own traces. `None` if the query
/// doesn't parse.
pub fn query_span_attribute(query: &str) -> Option<KeyValue> {
    strip_literals(query).map(|stripped| KeyValue::new("sql.query", stripped))
}

/// Validates the query using the query engine. Returns the rewritten query and
/// the tables it reads.
pub async fn validate_query(
    query: String,
    project_id: Uuid,
    policy: &AccessPolicy,
    query_engine: Arc<QueryEngine>,
) -> Result<(String, Vec<String>), SqlQueryError> {
    let tracer = global::tracer("app-server");
    let mut span = tracer.start("validate_sql_query");
    if let Some(attribute) = query_span_attribute(&query) {
        span.set_attribute(attribute);
    }
    span.set_attribute(KeyValue::new("project_id", project_id.to_string()));
    span.set_attribute(KeyValue::new("sql.policy", policy.to_view_arg()));

    let validation_result = query_engine.validate_query(query, project_id, policy).await;

    let validated = match validation_result {
        Ok(QueryEngineValidationResult::Success {
            validated_query,
            tables,
        }) => (validated_query, tables),
        Ok(QueryEngineValidationResult::Error { error }) => {
            span.record_error(&std::io::Error::new(
                std::io::ErrorKind::Other,
                error.clone(),
            ));
            span.end();
            return Err(SqlQueryError::ValidationError(error));
        }
        Err(e) => {
            span.record_error(&std::io::Error::new(
                std::io::ErrorKind::Other,
                e.to_string(),
            ));
            span.end();
            return Err(SqlQueryError::ValidationError(e.to_string()));
        }
    };
    span.end();

    Ok(validated)
}

// Routes the query to the appropriate backend and runs it.
pub async fn route_and_run_query(
    pool: &PgPool,
    cache: Arc<Cache>,
    clickhouse_ro: Arc<ClickhouseReadonlyClient>,
    project_id: Uuid,
    query: String,
    parameters: HashMap<String, Value>,
    source: SqlQuerySource,
) -> Result<Bytes, SqlQueryError> {
    let config = get_workspace_deployment(pool, cache.clone(), project_id).await;
    let deployment_config = match config {
        Ok(config) => config,
        Err(e) => return Err(SqlQueryError::InternalError(e.to_string())),
    };

    match deployment_config.mode {
        DeploymentMode::CLOUD => {
            ch::query(clickhouse_ro, project_id, query, parameters, source).await
        }
        DeploymentMode::HYBRID => {
            data_plane::query(cache, deployment_config, project_id, query, parameters).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SqlQueryError, escape_bind_markers};

    #[test]
    fn escape_bind_markers_doubles_every_question_mark() {
        assert_eq!(
            escape_bind_markers("SELECT match(c, 'a.?b'), '?fields' WHERE x = '??'"),
            "SELECT match(c, 'a.??b'), '??fields' WHERE x = '????'"
        );
        assert_eq!(escape_bind_markers("SELECT 1"), "SELECT 1");
    }

    #[test]
    fn unavailable_message_is_shown_verbatim() {
        // The ClickHouse-error sanitizer cuts at the first `AS`/`SELECT`, which
        // `CLICKHOUSE_POSTGRES_PASSWORD` would trigger; our own message must not go through it.
        let msg = "set CLICKHOUSE_POSTGRES_USER and CLICKHOUSE_POSTGRES_PASSWORD (see the README).";
        assert_eq!(
            SqlQueryError::Unavailable(msg.to_string()).to_string(),
            serde_json::json!({ "error": format!("Error executing query: {msg}") }).to_string()
        );
        assert!(
            !SqlQueryError::BadResponseError(msg.to_string())
                .to_string()
                .contains("PASSWORD")
        );
    }
}

//! Estimating, starting, reading and cancelling imports. The HTTP surfaces in
//! `routes.rs` only translate auth and status codes.

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use rand::seq::SliceRandom;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::{
    ImportMessage,
    db::{self as imports_db, ImportStatus, ItemStatus, NewTraceImport, TraceImport},
    publish,
    source::{SourceError, TraceSource, build_source},
    trace::ImportedTrace,
};
use crate::{
    cache::Cache,
    data_plane::crypto,
    db::DB,
    env::trace_imports::{DEFAULT_TRACES, ESTIMATE_SAMPLE_TRACES, MAX_TRACES},
    features::{Feature, is_feature_enabled},
    mq::MessageQueue,
    utils::limits::get_workspace_bytes_limit_exceeded,
};

/// How far back an import reads when the request names no start time.
const DEFAULT_LOOKBACK_DAYS: i64 = 7;
const LIST_LIMIT: i64 = 100;

#[derive(thiserror::Error, Debug)]
pub enum ImportError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Source(#[from] SourceError),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    /// The connector, e.g. `langsmith`.
    pub source: String,
    /// Source-specific; encrypted at rest and dropped when the import ends.
    #[serde(default = "empty_object", deserialize_with = "object_or_empty")]
    pub credentials: Value,
    /// Source-specific, non-secret (project, region). Optional: a missing or
    /// null config is `{}`, every source's defaults.
    #[serde(default = "empty_object", deserialize_with = "object_or_empty")]
    pub config: Value,
    /// Only traces started at or after this. Defaults to a week ago.
    pub start_time: Option<DateTime<Utc>>,
    /// At most this many traces. Defaults to `TRACE_IMPORT_DEFAULT_TRACES`;
    /// at most `TRACE_IMPORT_MAX_TRACES`.
    pub max_traces: Option<usize>,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// `null` as `{}`, so sources parse an omitted and a null object alike.
fn object_or_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Value, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Null => empty_object(),
        value => value,
    })
}

/// What the import would add to the workspace's data usage, before starting
/// it. Sizes are approximate: they extrapolate from a few of the newest
/// traces.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportEstimate {
    /// Root traces in range, when the source can count them.
    pub matching_traces: Option<u64>,
    /// `min(matching, maxTraces)`, or `maxTraces` when the source can't count.
    pub traces_to_import: u64,
    pub max_traces: usize,
    pub sampled_traces: usize,
    pub average_trace_bytes: Option<u64>,
    pub estimated_bytes: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceImportResponse {
    pub id: Uuid,
    pub source: String,
    pub status: ImportStatus,
    pub config: Value,
    pub start_time: DateTime<Utc>,
    pub max_traces: i32,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub traces: TraceCounts,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TraceCounts {
    /// Picked and not already in the project.
    pub total: i32,
    /// Picked but already in the project (an earlier import).
    pub skipped: i32,
    pub pending: i64,
    pub copying: i64,
    /// Published to ingestion.
    pub copied: i64,
    pub failed: i64,
}

#[derive(Clone)]
pub struct ImportServices {
    pub db: Arc<DB>,
    pub cache: Arc<Cache>,
    pub queue: Arc<MessageQueue>,
    pub clickhouse: clickhouse::Client,
}

struct Plan {
    source: Box<dyn TraceSource>,
    start_time: DateTime<Utc>,
    max_traces: usize,
}

fn plan(request: &ImportRequest) -> Result<Plan, ImportError> {
    let start_time = request
        .start_time
        .unwrap_or_else(|| Utc::now() - Duration::days(DEFAULT_LOOKBACK_DAYS));
    if start_time > Utc::now() {
        return Err(ImportError::BadRequest(
            "startTime must be in the past".to_string(),
        ));
    }
    // Stored as an INTEGER.
    let limit = MAX_TRACES.get().min(i32::MAX as usize);
    let max_traces = request
        .max_traces
        .unwrap_or(DEFAULT_TRACES.get().min(limit));
    if max_traces == 0 || max_traces > limit {
        return Err(ImportError::BadRequest(format!(
            "maxTraces must be between 1 and {limit}"
        )));
    }
    let source = build_source(&request.source, &request.credentials, &request.config)?;
    Ok(Plan {
        source,
        start_time,
        max_traces,
    })
}

pub async fn estimate(request: ImportRequest) -> Result<ImportEstimate, ImportError> {
    let plan = plan(&request)?;
    let matching_traces = plan.source.count_traces(plan.start_time).await?;
    let first_page = plan.source.list_traces(plan.start_time, None).await?;
    log::debug!(
        "Trace import estimate [{}]: start_time {}, matching {matching_traces:?}, first page {} ids, next cursor: {}",
        request.source,
        plan.start_time,
        first_page.trace_ids.len(),
        first_page.next_cursor.is_some()
    );

    let mut picks = first_page.trace_ids;
    let listed = picks.len() as u64;
    picks.shuffle(&mut rand::rng());
    picks.truncate(ESTIMATE_SAMPLE_TRACES.get());
    let mut sizes: Vec<u64> = Vec::new();
    let mut fetch_error: Option<SourceError> = None;
    let fetched = plan.source.fetch_traces(&picks, plan.start_time).await;
    for (source_trace_id, trace) in picks.iter().zip(fetched) {
        match trace {
            Ok(trace) => sizes.push(approximate_bytes(&trace)),
            Err(e @ SourceError::Unauthorized(_)) => return Err(e.into()),
            // The import would fail only this trace, so the estimate skips it.
            Err(e) => {
                log::warn!("Trace import estimate: skipping trace {source_trace_id}: {e}");
                // An outage outranks a trace-specific error, whatever the
                // order, so the same failures always answer the same status.
                let replace = match &fetch_error {
                    None => true,
                    Some(kept) => {
                        !matches!(kept, SourceError::Unavailable(_))
                            && matches!(e, SourceError::Unavailable(_))
                    }
                };
                if replace {
                    fetch_error = Some(e);
                }
            }
        }
    }
    // When no trace could be read, the failure is the source's, not a trace's.
    if let (true, Some(e)) = (sizes.is_empty(), fetch_error) {
        return Err(e.into());
    }

    let cap = plan.max_traces as u64;
    // A first page with no cursor is the whole range.
    let known_total = matching_traces.or((first_page.next_cursor.is_none()).then_some(listed));
    let traces_to_import = known_total.map(|n| n.min(cap)).unwrap_or(cap);
    let average_trace_bytes =
        (!sizes.is_empty()).then(|| sizes.iter().sum::<u64>() / sizes.len() as u64);
    Ok(ImportEstimate {
        matching_traces: known_total,
        traces_to_import,
        max_traces: plan.max_traces,
        sampled_traces: sizes.len(),
        average_trace_bytes,
        estimated_bytes: average_trace_bytes.map(|avg| avg * traces_to_import),
    })
}

/// Roughly what ingestion bills for the trace: names plus attribute and
/// event payloads.
fn approximate_bytes(trace: &ImportedTrace) -> u64 {
    trace
        .spans
        .iter()
        .map(|span| {
            let attributes: usize = span
                .attributes
                .iter()
                .map(|(key, value)| key.len() + value.to_string().len())
                .sum();
            let events: usize = span
                .events
                .iter()
                .map(|event| {
                    event.name.len() + Value::Object(event.attributes.clone()).to_string().len()
                })
                .sum();
            (64 + span.name.len() + attributes + events) as u64
        })
        .sum()
}

pub async fn create(
    services: &ImportServices,
    project_id: Uuid,
    request: ImportRequest,
) -> Result<TraceImportResponse, ImportError> {
    let plan = plan(&request)?;
    if is_feature_enabled(Feature::UsageLimit) {
        let exceeded = get_workspace_bytes_limit_exceeded(
            services.db.clone(),
            services.clickhouse.clone(),
            services.cache.clone(),
            services.queue.clone(),
            project_id,
        )
        .await;
        if exceeded.is_ok_and(|exceeded| exceeded) {
            return Err(ImportError::Forbidden(
                "Workspace data limit exceeded".to_string(),
            ));
        }
    }

    let id = Uuid::new_v4();
    crypto::check_key()?;
    let (secrets_nonce, secrets_value) =
        crypto::encrypt(&id.to_string(), &request.credentials.to_string())?;

    let import = imports_db::insert_import(
        &services.db.pool,
        &NewTraceImport {
            id,
            project_id,
            source: &request.source,
            config: &request.config,
            secrets_nonce: &secrets_nonce,
            secrets_value: &secrets_value,
            start_time: plan.start_time,
            max_traces: plan.max_traces as i32,
        },
    )
    .await?;

    let message = ImportMessage::Discover {
        project_id,
        import_id: id,
    };
    if let Err(e) = publish(&services.queue, &message).await {
        imports_db::end_import(
            &services.db.pool,
            project_id,
            id,
            ImportStatus::Failed,
            "Failed to start the import",
        )
        .await?;
        return Err(ImportError::Internal(e));
    }

    describe(services, import).await
}

pub async fn get(
    services: &ImportServices,
    project_id: Uuid,
    import_id: Uuid,
) -> Result<TraceImportResponse, ImportError> {
    let import = imports_db::get_import(&services.db.pool, project_id, import_id)
        .await?
        .ok_or_else(|| ImportError::NotFound("Trace import not found".to_string()))?;
    describe(services, import).await
}

pub async fn list(
    services: &ImportServices,
    project_id: Uuid,
) -> Result<Vec<TraceImportResponse>, ImportError> {
    let imports = imports_db::list_imports(&services.db.pool, project_id, LIST_LIMIT).await?;
    let mut described = Vec::with_capacity(imports.len());
    for import in imports {
        described.push(describe(services, import).await?);
    }
    Ok(described)
}

pub async fn cancel(
    services: &ImportServices,
    project_id: Uuid,
    import_id: Uuid,
) -> Result<TraceImportResponse, ImportError> {
    let import = imports_db::get_import(&services.db.pool, project_id, import_id)
        .await?
        .ok_or_else(|| ImportError::NotFound("Trace import not found".to_string()))?;
    if !import.status.is_active() {
        return Err(ImportError::BadRequest(
            "Only a running import can be cancelled".to_string(),
        ));
    }
    imports_db::end_import(
        &services.db.pool,
        project_id,
        import_id,
        ImportStatus::Cancelled,
        "Import cancelled",
    )
    .await?;
    get(services, project_id, import_id).await
}

async fn describe(
    services: &ImportServices,
    import: TraceImport,
) -> Result<TraceImportResponse, ImportError> {
    let mut traces = TraceCounts {
        total: import.total_traces,
        skipped: import.skipped_traces,
        ..Default::default()
    };
    for row in imports_db::count_items(&services.db.pool, import.id).await? {
        let slot = match row.status {
            ItemStatus::Pending => &mut traces.pending,
            ItemStatus::Copying => &mut traces.copying,
            ItemStatus::Copied => &mut traces.copied,
            ItemStatus::Failed => &mut traces.failed,
        };
        *slot = row.count;
    }
    Ok(TraceImportResponse {
        id: import.id,
        source: import.source,
        status: import.status,
        config: import.config,
        start_time: import.start_time,
        max_traces: import.max_traces,
        error: import.error,
        created_at: import.created_at,
        updated_at: import.updated_at,
        finished_at: import.finished_at,
        traces,
    })
}

/// The credentials the import was created with, while it still holds them.
pub fn credentials(import: &TraceImport) -> anyhow::Result<Value> {
    let (Some(nonce), Some(value)) = (&import.secrets_nonce, &import.secrets_value) else {
        anyhow::bail!("Import credentials are no longer stored");
    };
    let raw = crypto::decrypt(&import.id.to_string(), nonce, value)?;
    Ok(serde_json::from_str(&raw)?)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn config_and_credentials_are_optional() {
        for body in [
            json!({"source": "langfuse"}),
            json!({"source": "langfuse", "config": null, "credentials": null}),
        ] {
            let request: ImportRequest = serde_json::from_value(body).unwrap();
            assert_eq!(request.config, json!({}));
            assert_eq!(request.credentials, json!({}));
        }
    }
}

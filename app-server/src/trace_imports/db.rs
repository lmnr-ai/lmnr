use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(sqlx::Type, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    Discovering,
    Copying,
    Completed,
    Failed,
    Cancelled,
}

impl ImportStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Discovering | Self::Copying)
    }
}

/// `pending` → `copying` → `copied` (published to ingestion). Any step but
/// the last can end in `failed`; `copied` is terminal and overrides a sweep
/// failure that raced a finished publish.
#[derive(sqlx::Type, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[sqlx(type_name = "TEXT", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum ItemStatus {
    Pending,
    Copying,
    Copied,
    Failed,
}

#[derive(FromRow, Clone)]
pub struct TraceImport {
    pub id: Uuid,
    pub project_id: Uuid,
    pub source: String,
    pub status: ImportStatus,
    pub config: Value,
    pub secrets_nonce: Option<String>,
    pub secrets_value: Option<String>,
    pub start_time: DateTime<Utc>,
    pub max_traces: i32,
    pub total_traces: i32,
    pub skipped_traces: i32,
    pub error: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
}

/// A macro so queries can `concat!` it: sqlx only takes static SQL.
macro_rules! import_columns {
    () => {
        "id, project_id, source, status, config, secrets_nonce, secrets_value, start_time,
         max_traces, total_traces, skipped_traces, error, created_at, updated_at, finished_at"
    };
}

pub struct NewTraceImport<'a> {
    pub id: Uuid,
    pub project_id: Uuid,
    pub source: &'a str,
    pub config: &'a Value,
    pub secrets_nonce: &'a str,
    pub secrets_value: &'a str,
    pub start_time: DateTime<Utc>,
    pub max_traces: i32,
}

pub async fn insert_import(pool: &PgPool, new: &NewTraceImport<'_>) -> Result<TraceImport> {
    let row = sqlx::query_as::<_, TraceImport>(concat!(
        "INSERT INTO trace_imports (id, project_id, source, config, secrets_nonce, secrets_value,
            start_time, max_traces)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING ",
        import_columns!()
    ))
    .bind(new.id)
    .bind(new.project_id)
    .bind(new.source)
    .bind(new.config)
    .bind(new.secrets_nonce)
    .bind(new.secrets_value)
    .bind(new.start_time)
    .bind(new.max_traces)
    .fetch_one(pool)
    .await?;
    Ok(row)
}

pub async fn get_import(pool: &PgPool, project_id: Uuid, id: Uuid) -> Result<Option<TraceImport>> {
    let row = sqlx::query_as::<_, TraceImport>(concat!(
        "SELECT ",
        import_columns!(),
        " FROM trace_imports WHERE id = $1 AND project_id = $2"
    ))
    .bind(id)
    .bind(project_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn list_imports(pool: &PgPool, project_id: Uuid, limit: i64) -> Result<Vec<TraceImport>> {
    let rows = sqlx::query_as::<_, TraceImport>(concat!(
        "SELECT ",
        import_columns!(),
        " FROM trace_imports WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2"
    ))
    .bind(project_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// One sampled source trace and the Laminar id it is imported under.
pub struct SampledTrace {
    pub source_trace_id: String,
    pub trace_id: Uuid,
}

/// Records the sample and moves the import to `copying`, atomically, so a
/// redelivered discovery neither doubles the sample nor runs twice. Traces
/// an earlier import of the project holds are left out: any item that did
/// not fail, and a failed one whose spans may have been published (its
/// `start_time` is set, see [`mark_item_publishing`]). The partial unique
/// index on `(project_id, trace_id)` enforces it. Returns the source ids to
/// copy, or `None` when the import was no longer discovering.
pub async fn record_sample(
    pool: &PgPool,
    project_id: Uuid,
    import_id: Uuid,
    sample: &[SampledTrace],
) -> Result<Option<Vec<String>>> {
    let mut tx = pool.begin().await?;
    let discovering: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM trace_imports
         WHERE id = $1 AND project_id = $2 AND status = 'discovering'
         FOR UPDATE",
    )
    .bind(import_id)
    .bind(project_id)
    .fetch_optional(&mut *tx)
    .await?;
    if discovering.is_none() {
        return Ok(None);
    }

    let source_ids: Vec<&str> = sample.iter().map(|t| t.source_trace_id.as_str()).collect();
    let trace_ids: Vec<Uuid> = sample.iter().map(|t| t.trace_id).collect();
    let inserted: Vec<String> = sqlx::query_scalar(
        "INSERT INTO trace_import_items (import_id, project_id, source_trace_id, trace_id)
         SELECT $1, $2, source_trace_id, trace_id
         FROM UNNEST($3::text[], $4::uuid[]) AS s(source_trace_id, trace_id)
         ON CONFLICT DO NOTHING
         RETURNING source_trace_id",
    )
    .bind(import_id)
    .bind(project_id)
    .bind(&source_ids)
    .bind(&trace_ids)
    .fetch_all(&mut *tx)
    .await?;

    let status = if inserted.is_empty() {
        ImportStatus::Completed
    } else {
        ImportStatus::Copying
    };
    sqlx::query(
        "UPDATE trace_imports
         SET status = $2, total_traces = $3, skipped_traces = $4, updated_at = NOW(),
             finished_at = CASE WHEN $2 = 'completed' THEN NOW() END,
             secrets_nonce = CASE WHEN $2 = 'completed' THEN NULL ELSE secrets_nonce END,
             secrets_value = CASE WHEN $2 = 'completed' THEN NULL ELSE secrets_value END
         WHERE id = $1",
    )
    .bind(import_id)
    .bind(status)
    .bind(inserted.len() as i32)
    .bind((sample.len() - inserted.len()) as i32)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(inserted))
}

/// Ends an active import as `failed` or `cancelled`. Its pending traces fail
/// with it; a copy already in flight finishes. Credentials are dropped.
/// Returns whether the import was still active.
pub async fn end_import(
    pool: &PgPool,
    project_id: Uuid,
    import_id: Uuid,
    status: ImportStatus,
    error: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let ended = sqlx::query(
        "UPDATE trace_imports
         SET status = $3, error = $4, updated_at = NOW(), finished_at = NOW(),
             secrets_nonce = NULL, secrets_value = NULL
         WHERE id = $1 AND project_id = $2 AND status IN ('discovering', 'copying')",
    )
    .bind(import_id)
    .bind(project_id)
    .bind(status)
    .bind(error)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if ended {
        sqlx::query(
            "UPDATE trace_import_items SET status = 'failed', error = $2, updated_at = NOW()
             WHERE import_id = $1 AND status = 'pending'",
        )
        .bind(import_id)
        .bind(error)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ended)
}

/// Claims a pending trace for copying. `None` when another delivery claimed
/// it first or the import ended.
pub async fn claim_item(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
) -> Result<Option<Uuid>> {
    let trace_id = sqlx::query_scalar(
        "UPDATE trace_import_items SET status = 'copying', updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2 AND status = 'pending'
         RETURNING trace_id",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .fetch_optional(pool)
    .await?;
    Ok(trace_id)
}

/// Marks claimed traces as still being copied, so the sweep doesn't time out
/// a copy that is only slow (a source's rate limit). Items the sweep or a
/// cancel already ended stay ended.
pub async fn touch_items(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_ids: &[String],
) -> Result<()> {
    sqlx::query(
        "UPDATE trace_import_items SET updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = ANY($2) AND status = 'copying'",
    )
    .bind(import_id)
    .bind(source_trace_ids)
    .execute(pool)
    .await?;
    Ok(())
}

/// Records the trace's start right before its first span is published. A
/// failed item with a `start_time` may have stored spans, so it keeps the
/// trace from being imported again; one without never published anything.
/// False when the item is no longer `copying` (the sweep timed it out): the
/// caller must not publish, or the spans would land under a failed item
/// that a later import may take again.
pub async fn mark_item_publishing(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
    start_time: DateTime<Utc>,
) -> Result<bool> {
    let marked = sqlx::query(
        "UPDATE trace_import_items SET start_time = $3, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2 AND status = 'copying'",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .bind(start_time)
    .execute(pool)
    .await?
    .rows_affected()
        > 0;
    Ok(marked)
}

/// Not gated on `copying`: the spans are published, so an item the sweep
/// failed meanwhile (its heartbeat could not be written) is copied after all.
pub async fn mark_item_copied(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
    span_count: i32,
    start_time: DateTime<Utc>,
) -> Result<()> {
    sqlx::query(
        "UPDATE trace_import_items
         SET status = 'copied', span_count = $3, start_time = $4, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .bind(span_count)
    .bind(start_time)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn fail_items(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_ids: &[String],
    error: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE trace_import_items SET status = 'failed', error = $3, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = ANY($2) AND status <> 'copied'",
    )
    .bind(import_id)
    .bind(source_trace_ids)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(FromRow)]
pub struct StatusCount {
    pub status: ItemStatus,
    pub count: i64,
}

pub async fn count_items(pool: &PgPool, import_id: Uuid) -> Result<Vec<StatusCount>> {
    let rows = sqlx::query_as::<_, StatusCount>(
        "SELECT status, COUNT(*) AS count FROM trace_import_items
         WHERE import_id = $1
         GROUP BY status",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Marks a discovering import as alive, so the sweep doesn't take its
/// `Discover` for lost.
pub async fn touch_import(pool: &PgPool, import_id: Uuid) -> Result<()> {
    sqlx::query(
        "UPDATE trace_imports SET updated_at = NOW() WHERE id = $1 AND status = 'discovering'",
    )
    .bind(import_id)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(FromRow)]
pub struct StalledImport {
    pub project_id: Uuid,
    pub id: Uuid,
}

/// Discovering imports untouched since `before`: their `Discover` was lost (a
/// crash after the import was created, or mid-discovery). Touches them, so
/// one replica re-publishes each per timeout.
pub async fn claim_stalled_discoveries(
    pool: &PgPool,
    before: DateTime<Utc>,
) -> Result<Vec<StalledImport>> {
    let rows = sqlx::query_as::<_, StalledImport>(
        "UPDATE trace_imports SET updated_at = NOW()
         WHERE status = 'discovering' AND updated_at < $1
         RETURNING project_id, id",
    )
    .bind(before)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

#[derive(FromRow)]
pub struct PendingItem {
    pub import_id: Uuid,
    pub project_id: Uuid,
    pub source_trace_id: String,
}

/// Pending traces of copying imports untouched since `before`: their `Copy`
/// was lost (a crash before discovery published every batch) or is still
/// queued behind a long backlog. Touches them, so one replica re-publishes
/// each per timeout; a duplicate `Copy` is harmless (`claim_item`).
pub async fn claim_stalled_pending(
    pool: &PgPool,
    before: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<PendingItem>> {
    let rows = sqlx::query_as::<_, PendingItem>(
        "UPDATE trace_import_items SET updated_at = NOW()
         WHERE (import_id, source_trace_id) IN (
             SELECT i.import_id, i.source_trace_id
             FROM trace_import_items i
             JOIN trace_imports t ON t.id = i.import_id
             WHERE i.status = 'pending' AND t.status = 'copying' AND i.updated_at < $1
             ORDER BY i.updated_at
             LIMIT $2
             FOR UPDATE OF i SKIP LOCKED
         )
         RETURNING import_id, project_id, source_trace_id",
    )
    .bind(before)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Fails traces stuck mid-copy: the worker died, or its message was
/// redelivered after the claim.
pub async fn fail_stuck_items(pool: &PgPool, before: DateTime<Utc>) -> Result<u64> {
    let failed = sqlx::query(
        "UPDATE trace_import_items
         SET status = 'failed', error = 'Copy did not finish', updated_at = NOW()
         WHERE status = 'copying' AND updated_at < $1",
    )
    .bind(before)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(failed)
}

/// Completes copying imports whose every trace is copied or failed, and drops
/// their credentials.
pub async fn complete_finished_imports(pool: &PgPool) -> Result<u64> {
    let completed = sqlx::query(
        "UPDATE trace_imports t
         SET status = 'completed', updated_at = NOW(), finished_at = NOW(),
             secrets_nonce = NULL, secrets_value = NULL
         WHERE t.status = 'copying'
           AND NOT EXISTS (
               SELECT 1 FROM trace_import_items i
               WHERE i.import_id = t.id AND i.status IN ('pending', 'copying')
           )",
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(completed)
}

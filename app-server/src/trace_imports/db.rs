use anyhow::{Result, bail};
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

/// `pending` → `copying` (being published) → `copied`. Any step but the last
/// can end in `failed`; `copied` is terminal and overrides a sweep failure
/// that raced a finished publish.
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
/// `start_time` is set, see [`claim_item`]). The partial unique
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

/// Source ids of the import's traces still waiting to be copied.
pub async fn pending_source_ids(pool: &PgPool, import_id: Uuid) -> Result<Vec<String>> {
    let ids = sqlx::query_scalar(
        "SELECT source_trace_id FROM trace_import_items
         WHERE import_id = $1 AND status = 'pending'",
    )
    .bind(import_id)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

#[derive(FromRow)]
pub struct PendingItem {
    pub source_trace_id: String,
    pub trace_id: Uuid,
}

/// The traces among `source_trace_ids` still pending, so a repeated `Copy`
/// doesn't fetch traces already stored or failed.
pub async fn pending_items(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_ids: &[String],
) -> Result<Vec<PendingItem>> {
    let rows = sqlx::query_as::<_, PendingItem>(
        "SELECT source_trace_id, trace_id FROM trace_import_items
         WHERE import_id = $1 AND source_trace_id = ANY($2) AND status = 'pending'",
    )
    .bind(import_id)
    .bind(source_trace_ids)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Claims a pending trace right before its first span is published, and
/// records its start. A failed item with a `start_time` may have stored
/// spans, so it keeps the trace from being imported again; one without never
/// published anything. False when another delivery claimed it first or the
/// import ended: the caller must not publish.
pub async fn claim_item(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
    start_time: DateTime<Utc>,
) -> Result<bool> {
    let claimed = sqlx::query(
        "UPDATE trace_import_items SET status = 'copying', start_time = $3, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2 AND status = 'pending'",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .bind(start_time)
    .execute(pool)
    .await?
    .rows_affected()
        > 0;
    Ok(claimed)
}

/// Not gated on `copying`: the spans are published, so an item the sweep
/// failed meanwhile (a publish slower than the stuck timeout) is copied after
/// all.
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

/// Fails a trace that is still `from`: `pending` before the claim, so a trace
/// another delivery has claimed is left to it, and `copying` after.
pub async fn fail_item(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
    from: ItemStatus,
    error: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE trace_import_items SET status = 'failed', error = $4, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2 AND status = $3",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .bind(from)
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

/// Fails traces whose publish started before `before` and never finished: the
/// worker died mid-publish. Their `start_time` stays set, since part of the
/// trace may be stored.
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
/// their credentials. `import_id` limits it to one import.
pub async fn complete_finished_imports(pool: &PgPool, import_id: Option<Uuid>) -> Result<u64> {
    let completed = sqlx::query(
        "UPDATE trace_imports t
         SET status = 'completed', updated_at = NOW(), finished_at = NOW(),
             secrets_nonce = NULL, secrets_value = NULL
         WHERE t.status = 'copying'
           AND ($1::uuid IS NULL OR t.id = $1)
           AND NOT EXISTS (
               SELECT 1 FROM trace_import_items i
               WHERE i.import_id = t.id AND i.status IN ('pending', 'copying')
           )",
    )
    .bind(import_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(completed)
}

/// Records an upload: an import whose traces arrive with the request instead of
/// being read from a source. It has no credentials and starts at `copying`, so
/// the sweep covers a replica that dies half-way.
pub async fn insert_upload(
    pool: &PgPool,
    id: Uuid,
    project_id: Uuid,
    source: &str,
    traces: i32,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO trace_imports (id, project_id, source, status, start_time, max_traces)
         VALUES ($1, $2, $3, 'copying', NOW(), $4)",
    )
    .bind(id)
    .bind(project_id)
    .bind(source)
    .bind(traces)
    .execute(pool)
    .await?;
    Ok(())
}

/// Tries to claim an upload whose holder keeps releasing its own claim.
const UPLOAD_CLAIM_ATTEMPTS: usize = 3;

pub enum UploadClaim {
    /// The caller publishes the trace.
    Claimed,
    /// Another import or upload of the project holds it, in this state.
    Held(ItemStatus),
}

/// Claims a trace right before its first span is published, see [`claim_item`].
/// The partial unique index on `(project_id, trace_id)` lets one upload win.
/// Errs when nobody holds the trace but it can't be claimed either: it is
/// listed again in the upload that just released it.
pub async fn claim_uploaded_item(
    pool: &PgPool,
    import_id: Uuid,
    project_id: Uuid,
    source_trace_id: &str,
    trace_id: Uuid,
    start_time: DateTime<Utc>,
) -> Result<UploadClaim> {
    for _ in 0..UPLOAD_CLAIM_ATTEMPTS {
        let inserted = sqlx::query(
            "INSERT INTO trace_import_items
                 (import_id, project_id, source_trace_id, trace_id, status, start_time)
             VALUES ($1, $2, $3, $4, 'copying', $5)
             ON CONFLICT DO NOTHING",
        )
        .bind(import_id)
        .bind(project_id)
        .bind(source_trace_id)
        .bind(trace_id)
        .bind(start_time)
        .execute(pool)
        .await?
        .rows_affected()
            > 0;
        if inserted {
            return Ok(UploadClaim::Claimed);
        }
        let holder: Option<ItemStatus> = sqlx::query_scalar(
            "SELECT status FROM trace_import_items
             WHERE project_id = $1 AND trace_id = $2
               AND (status <> 'failed' OR start_time IS NOT NULL)",
        )
        .bind(project_id)
        .bind(trace_id)
        .fetch_optional(pool)
        .await?;
        // None: released between the two statements, so it is free again.
        if let Some(status) = holder {
            return Ok(UploadClaim::Held(status));
        }
    }
    bail!("Trace {trace_id} could not be claimed, though no upload holds it")
}

/// Fails a claimed trace none of whose spans were published. Clearing
/// `start_time` lets a later upload claim it.
pub async fn release_item(
    pool: &PgPool,
    import_id: Uuid,
    source_trace_id: &str,
    error: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE trace_import_items
         SET status = 'failed', start_time = NULL, error = $3, updated_at = NOW()
         WHERE import_id = $1 AND source_trace_id = $2",
    )
    .bind(import_id)
    .bind(source_trace_id)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

/// Completes an upload with its counts. A cancelled one stays cancelled.
pub async fn finish_upload(pool: &PgPool, import_id: Uuid, skipped: i32) -> Result<()> {
    sqlx::query(
        "UPDATE trace_imports
         SET status = CASE WHEN status = 'copying' THEN 'completed' ELSE status END,
             total_traces = (SELECT COUNT(*) FROM trace_import_items WHERE import_id = $1),
             skipped_traces = $2, updated_at = NOW(),
             finished_at = COALESCE(finished_at, NOW())
         WHERE id = $1",
    )
    .bind(import_id)
    .bind(skipped)
    .execute(pool)
    .await?;
    Ok(())
}

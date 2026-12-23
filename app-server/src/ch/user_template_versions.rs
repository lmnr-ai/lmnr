//! Versioning tables, one pair per [`VersionKind`], both written by the
//! versioning consumer:
//!   - `*_versions` — one row per SPAN, its resolved version. Write-once: rows
//!     are never corrected after insert (transition-window spans keep the
//!     version resolved at classification time).
//!   - `*_version_defs` — one row per MINT, carrying the version's static text
//!     and provenance. An analysis journal; nothing reads it.
//!
//! Callers work with the kind-neutral [`SpanVersion`] / [`VersionDef`] and this
//! module maps them onto each table's row type.

use anyhow::Result;
use clickhouse::{Row, RowOwned, RowWrite};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ch::utils::chrono_to_nanoseconds;
use crate::traces::sp_versioning::VersionKind;
use crate::utils::{sanitize_string, truncate_chars};

/// One span's resolved version.
#[derive(Debug, Clone)]
pub struct SpanVersion {
    pub project_id: Uuid,
    pub trace_id: Uuid,
    pub span_id: Uuid,
    pub agent_hash: String,
    /// Turn position of the versioned text.
    pub has_history: bool,
    pub version_hash: String,
    pub created_at: i64,
}

impl SpanVersion {
    pub fn new(
        project_id: Uuid,
        trace_id: Uuid,
        span_id: Uuid,
        agent_hash: &str,
        has_history: bool,
        version_hash: &str,
    ) -> Self {
        Self {
            project_id,
            trace_id,
            span_id,
            agent_hash: agent_hash.to_string(),
            has_history,
            version_hash: version_hash.to_string(),
            created_at: chrono_to_nanoseconds(chrono::Utc::now()),
        }
    }
}

#[derive(Row, Serialize, Debug, Clone)]
struct CHUserTemplateVersion {
    #[serde(with = "clickhouse::serde::uuid")]
    project_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    span_id: Uuid,
    agent_hash: String,
    has_history: bool,
    version_hash: String,
    created_at: i64,
}

impl From<&SpanVersion> for CHUserTemplateVersion {
    fn from(row: &SpanVersion) -> Self {
        Self {
            project_id: row.project_id,
            trace_id: row.trace_id,
            span_id: row.span_id,
            agent_hash: row.agent_hash.clone(),
            has_history: row.has_history,
            version_hash: row.version_hash.clone(),
            created_at: row.created_at,
        }
    }
}

pub async fn insert_version_rows(
    clickhouse: &clickhouse::Client,
    kind: VersionKind,
    rows: &[SpanVersion],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let rows: Vec<CHUserTemplateVersion> = rows.iter().map(Into::into).collect();
    insert_rows(clickhouse, kind.tables().versions, &rows).await
}

async fn insert_rows<T: RowOwned + RowWrite>(
    clickhouse: &clickhouse::Client,
    table: &str,
    rows: &[T],
) -> Result<()> {
    let mut insert = clickhouse
        .insert::<T>(table)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to start {table} insert: {e:?}"))?
        .with_setting("wait_for_async_insert", "0");
    for row in rows {
        insert.write(row).await?;
    }
    insert
        .end()
        .await
        .map_err(|e| anyhow::anyhow!("{table} insert failed: {e:?}"))
}

/// Journal row written once per version MINT (`*_version_defs`): the static
/// skeleton as text — the registry keeps only one-way line
/// hashes — plus the provenance needed to audit a mint (which rule allowed it,
/// how populated the window was, which span triggered it). Nothing in the
/// pipeline reads them.
#[derive(Debug, Clone)]
pub struct VersionDef {
    pub project_id: Uuid,
    pub agent_hash: String,
    /// Turn position of the minting partition.
    pub has_history: bool,
    pub version_hash: String,
    pub static_text: String,
    pub static_lines: u32,
    pub cluster_size: u16,
    pub window_len: u16,
    pub mint_gate: String,
    pub example_trace_id: Uuid,
    pub example_span_id: Uuid,
    pub created_at: i64,
}

/// Runaway guard only — a version's text is useless truncated, and real
/// templates sit far below this.
const STATIC_TEXT_MAX_CHARS: usize = 131_072;

impl VersionDef {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_id: Uuid,
        agent_hash: &str,
        has_history: bool,
        version_hash: &str,
        static_text: &str,
        static_lines: usize,
        cluster_size: usize,
        window_len: usize,
        mint_gate: &str,
        example_trace_id: Uuid,
        example_span_id: Uuid,
    ) -> Self {
        Self {
            project_id,
            agent_hash: agent_hash.to_string(),
            has_history,
            version_hash: version_hash.to_string(),
            static_text: truncate_chars(&sanitize_string(static_text), STATIC_TEXT_MAX_CHARS),
            static_lines: static_lines as u32,
            cluster_size: cluster_size as u16,
            window_len: window_len as u16,
            mint_gate: mint_gate.to_string(),
            example_trace_id,
            example_span_id,
            created_at: chrono_to_nanoseconds(chrono::Utc::now()),
        }
    }
}

#[derive(Row, Serialize, Debug, Clone)]
struct CHUserTemplateVersionDef {
    #[serde(with = "clickhouse::serde::uuid")]
    project_id: Uuid,
    agent_hash: String,
    has_history: bool,
    version_hash: String,
    static_text: String,
    static_lines: u32,
    cluster_size: u16,
    window_len: u16,
    mint_gate: String,
    #[serde(with = "clickhouse::serde::uuid")]
    example_trace_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    example_span_id: Uuid,
    created_at: i64,
}

impl From<&VersionDef> for CHUserTemplateVersionDef {
    fn from(def: &VersionDef) -> Self {
        Self {
            project_id: def.project_id,
            agent_hash: def.agent_hash.clone(),
            has_history: def.has_history,
            version_hash: def.version_hash.clone(),
            static_text: def.static_text.clone(),
            static_lines: def.static_lines,
            cluster_size: def.cluster_size,
            window_len: def.window_len,
            mint_gate: def.mint_gate.clone(),
            example_trace_id: def.example_trace_id,
            example_span_id: def.example_span_id,
            created_at: def.created_at,
        }
    }
}

pub async fn insert_version_def(
    clickhouse: &clickhouse::Client,
    kind: VersionKind,
    def: &VersionDef,
) -> Result<()> {
    insert_rows(
        clickhouse,
        kind.tables().defs,
        &[CHUserTemplateVersionDef::from(def)],
    )
    .await
}

/// Version the classifier recorded for one span, if any — the fallback when
/// the memo has expired (the user-task worker's re-resolution). Newest row
/// wins on at-least-once redelivery duplicates.
pub async fn fetch_span_version(
    clickhouse: &clickhouse::Client,
    kind: VersionKind,
    project_id: Uuid,
    trace_id: Uuid,
    span_id: Uuid,
) -> Result<Option<String>> {
    #[derive(Row, Deserialize)]
    struct VersionRow {
        version_hash: String,
    }
    let query = format!(
        "SELECT version_hash
         FROM {}
         WHERE project_id = {{project_id:UUID}}
           AND trace_id = {{trace_id:UUID}}
           AND span_id = {{span_id:UUID}}
         ORDER BY created_at DESC
         LIMIT 1",
        kind.tables().versions
    );
    let row = clickhouse
        .query(&query)
        .param("project_id", project_id)
        .param("trace_id", trace_id)
        .param("span_id", span_id)
        .fetch_optional::<VersionRow>()
        .await?;
    Ok(row.map(|r| r.version_hash))
}

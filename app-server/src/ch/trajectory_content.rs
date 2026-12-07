use std::sync::LazyLock;

use clickhouse::Row;
use clickhouse::insert::Insert;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ClickhouseInsertable, DataPlaneBatch, SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS, Table,
};
use crate::env;

/// Read once: flipping it needs a restart, like the other ingest tuning knobs.
pub static TRAJECTORY_CONTENT_WRITE_ENABLED: LazyLock<bool> =
    LazyLock::new(|| env::clickhouse::TRAJECTORY_CONTENT_WRITE_ENABLED.get());

/// `role` of a span's tool-definitions blob. Message rows carry
/// `crate::traces::prompt_hash::Role`, whose values share the same `Enum8`.
pub const TOOL_DEFINITIONS_ROLE: i8 = 5;

/// One `trajectory_content` row: a `unique_content` row plus where its content
/// first appeared. Keyed `(project_id, session_id, content_hash)`, where
/// `session_id` is the `unique_content` group. Inserted by field name, so
/// `ver`, `is_deleted` and `inserted_at` keep their defaults.
#[derive(Row, Serialize, Deserialize, Debug, Clone)]
pub struct CHTrajectoryContent {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    pub session_id: String,
    pub content_hash: [u8; 32],
    pub content: String,
    pub content_masks: Vec<(u32, u32, String)>,
    pub pii_checked: bool,
    /// Start time of the span the content first appeared in, in nanoseconds.
    pub start_time: i64,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    /// Index into the span's input or output array; 0 for tool definitions.
    pub position: u32,
    pub is_output: bool,
    pub role: i8,
}

/// A [`CHTrajectoryContent`] row re-inserted with its step embedding
/// (`ai_search::worker`). Same key and `start_time`, so the same `ver`: the
/// later insert replaces the original on merge. A separate type so the ingest
/// INSERT never names `embedding` (migration 91) and keeps working without it.
#[derive(Row, Serialize, Debug, Clone)]
pub struct CHTrajectoryContentEmbedded {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    pub session_id: String,
    pub content_hash: [u8; 32],
    pub content: String,
    pub content_masks: Vec<(u32, u32, String)>,
    pub pii_checked: bool,
    pub start_time: i64,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    pub position: u32,
    pub is_output: bool,
    pub role: i8,
    pub embedding: Vec<f32>,
}

impl CHTrajectoryContentEmbedded {
    pub fn new(row: CHTrajectoryContent, embedding: Vec<f32>) -> Self {
        Self {
            project_id: row.project_id,
            session_id: row.session_id,
            content_hash: row.content_hash,
            content: row.content,
            content_masks: row.content_masks,
            pii_checked: row.pii_checked,
            start_time: row.start_time,
            trace_id: row.trace_id,
            span_id: row.span_id,
            position: row.position,
            is_output: row.is_output,
            role: row.role,
            embedding,
        }
    }
}

pub async fn insert_embedded(
    clickhouse: &clickhouse::Client,
    rows: &[CHTrajectoryContentEmbedded],
) -> clickhouse::error::Result<()> {
    let mut insert = clickhouse
        .insert::<CHTrajectoryContentEmbedded>(Table::TrajectoryContent.as_str())
        .await?
        .with_setting("throw_on_max_partitions_per_insert_block", "0");
    for row in rows {
        insert.write(row).await?;
    }
    insert.end().await
}

impl ClickhouseInsertable for CHTrajectoryContent {
    const TABLE: Table = Table::TrajectoryContent;

    /// A block spanning more than `max_partitions_per_insert_block` months
    /// (clients with broken clocks) would otherwise fail, and with it every
    /// span batch in the async-insert flush.
    fn configure_insert(insert: Insert<Self>) -> Insert<Self> {
        insert
            .with_setting(
                "async_insert_busy_timeout_max_ms",
                SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS.as_str(),
            )
            .with_setting("throw_on_max_partitions_per_insert_block", "0")
    }

    fn to_data_plane_batch(items: Vec<Self>) -> DataPlaneBatch {
        DataPlaneBatch::TrajectoryContent(items)
    }
}

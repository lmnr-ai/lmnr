use clickhouse::Row;
use clickhouse::insert::Insert;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ClickhouseInsertable, DataPlaneBatch, SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS, Table,
};

/// One `trace_content` row: a message (or tool-definitions blob) stored once
/// under the trace that first wrote it. See `crate::ch::trace_tables`. Inserted by
/// field name.
#[derive(Row, Serialize, Deserialize, Debug, Clone)]
pub struct CHTraceContent {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    pub content_hash: [u8; 32],
    /// The writing span's start in nanoseconds; the partition key only.
    pub start_time: i64,
    /// Original-order JSON, byte-identical to the `unique_content` row.
    pub content: String,
    pub content_masks: Vec<(u32, u32, String)>,
    pub pii_checked: bool,
    /// 0 = plain JSON of one message.
    pub encoding: u8,
}

impl ClickhouseInsertable for CHTraceContent {
    const TABLE: Table = Table::TraceContent;

    fn configure_insert(insert: Insert<Self>) -> Insert<Self> {
        insert.with_setting(
            "async_insert_busy_timeout_max_ms",
            SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS.as_str(),
        )
    }

    fn to_data_plane_batch(items: Vec<Self>) -> DataPlaneBatch {
        DataPlaneBatch::TraceContent(items)
    }
}

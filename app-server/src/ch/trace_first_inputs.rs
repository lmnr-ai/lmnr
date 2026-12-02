use clickhouse::Row;
use clickhouse::insert::Insert;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    ClickhouseInsertable, DataPlaneBatch, SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS, Table,
};

/// One `trace_first_inputs` row: the earliest LLM span of a conversation in a
/// trace (`crate::ch::trace_tables::first_inputs`). Inserted by field name.
#[derive(Row, Serialize, Deserialize, Debug, Clone)]
pub struct CHTraceFirstInput {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    pub scope_key: [u8; 32],
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    /// Nanoseconds.
    pub start_time: i64,
    /// `u64::MAX - start in µs`: the earliest start wins the merge.
    pub ver: u64,
}

impl ClickhouseInsertable for CHTraceFirstInput {
    const TABLE: Table = Table::TraceFirstInputs;

    fn configure_insert(insert: Insert<Self>) -> Insert<Self> {
        insert.with_setting(
            "async_insert_busy_timeout_max_ms",
            SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS.as_str(),
        )
    }

    fn to_data_plane_batch(items: Vec<Self>) -> DataPlaneBatch {
        DataPlaneBatch::TraceFirstInputs(items)
    }
}

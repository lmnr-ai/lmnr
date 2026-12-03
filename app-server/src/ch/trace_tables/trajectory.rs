//! Reader of `signal_trajectory_v0` (CH migration 92): one trace's LLM, CACHED
//! and TOOL spans in one query, with every LLM output and each conversation's
//! opening input already resolved from `trace_content`. The migration's header
//! says which rows carry an input.

use anyhow::Result;
use clickhouse::Row;
use serde::Deserialize;
use uuid::Uuid;

use super::reader::{SPAN_ROW_COLUMNS, TraceSpanRow};

#[derive(Row, Deserialize, Debug, Clone)]
pub struct TrajectoryRow {
    /// Decoded from the leading columns: RowBinary is positional and the
    /// client runs without schema validation, so a nested struct reads its
    /// fields in order.
    pub span: TraceSpanRow,
    /// LLM rows: the full input when `input_included`, else empty. TOOL rows:
    /// the stored payload (a preview when offloaded).
    pub input: String,
    pub output: String,
    pub input_included: bool,
}

/// The trace's rows in `start_time` order.
pub async fn signal_trajectory(
    client: &clickhouse::Client,
    project_id: Uuid,
    trace_id: Uuid,
) -> Result<Vec<TrajectoryRow>> {
    let sql = format!(
        "SELECT {SPAN_ROW_COLUMNS}, input, output, input_included
         FROM signal_trajectory_v0(project_id = {{project_id:UUID}}, trace_id = {{trace_id:UUID}})"
    );
    Ok(client
        .query(&sql)
        .param("project_id", project_id)
        .param("trace_id", trace_id)
        .fetch_all()
        .await?)
}

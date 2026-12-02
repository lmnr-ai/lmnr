pub mod agent_prompts;
pub mod audit_events;
pub mod browser_events;
pub mod cloud;
pub mod data_plane;
pub mod datapoints;
pub mod unique_content;
pub mod evaluation_datapoints;
pub mod evaluation_logs;
pub mod labeling_queue_items;
pub mod limits;
pub mod logs;
pub mod notification_deliveries;
pub mod notifications;
#[cfg(feature = "signals")]
pub mod private;
pub mod service;
pub mod signal_events;
pub mod spans;
pub mod spans_large_io;
pub mod system_prompt_versions;
pub mod trace_tags;
pub mod trace_content;
pub mod trace_first_inputs;
pub mod trace_spans;
pub mod trace_tables;
pub mod traces;
pub mod traces_agg;
pub mod traces_static;
pub mod utils;

pub use data_plane::DataPlaneBatch;

use std::sync::LazyLock;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use clickhouse::{RowOwned, RowWrite, insert::Insert};
use serde::Serialize;

use crate::db::workspaces::WorkspaceDeployment;

/// Cap for CH's adaptive `async_insert_busy_timeout` on the hot ingest tables
/// (`spans`, `traces_agg`, `traces_static`, `unique_content`,
/// `spans_large_io`, and the `trace_tables` trio). Read once from `SPANS_CH_WAIT_FOR_ASYNC_INSERT_MS`, defaults to 400 ms when unset OR set to
/// an empty string (common with k8s ConfigMap keys whose values aren't filled in).
pub static SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS: LazyLock<String> =
    LazyLock::new(|| crate::env::clickhouse::ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS.get());

/// Bounds the whole INSERT request task awaited by `Insert::end()`. The clickhouse
/// crate dispatches the request (including the TCP dial) inside a spawned task and
/// `end()` simply awaits that task's JoinHandle, so this single timeout covers BOTH
/// a fresh dial that hangs (dead CH pod / blackholed endpoint) AND a connected-then-
/// silent socket: either way the handle never resolves, the timeout fires, the task
/// is aborted, and `end()` returns `Error::TimedOut`. That converts a silently
/// wedged ingest consumer into a `transient` error that Rabbit requeues, so the
/// connection heals in place once CH is reachable again.
///
/// Default is generous — large batches + materialized views can legitimately take a
/// while — but low enough that a dead endpoint is detected in a couple of minutes
/// rather than never. Read once from `CLICKHOUSE_INSERT_TIMEOUT_SECS`; `0` disables.
pub static INSERT_END_TIMEOUT: LazyLock<Option<Duration>> = LazyLock::new(|| {
    let secs = crate::env::clickhouse::INSERT_TIMEOUT_SECS.get();
    (secs > 0).then(|| Duration::from_secs(secs))
});

#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Table {
    Spans,
    TracesAgg,
    TracesStatic,
    NotificationDeliveries,
    Notifications,
    UniqueContent,
    SpansLargeIo,
    TraceSpans,
    TraceContent,
    TraceFirstInputs,
}

impl Table {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Table::Spans => "spans",
            Table::TracesAgg => "traces_agg",
            Table::TracesStatic => "traces_static",
            Table::NotificationDeliveries => "notification_deliveries",
            Table::Notifications => "notifications",
            Table::UniqueContent => "unique_content",
            Table::SpansLargeIo => "spans_large_io",
            Table::TraceSpans => "trace_spans",
            Table::TraceContent => "trace_content",
            Table::TraceFirstInputs => "trace_first_inputs",
        }
    }
}

/// Trait for ClickHouse row types that can be inserted directly or via data plane.
pub trait ClickhouseInsertable: RowOwned + RowWrite + Clone + Sized + Send + Sync {
    /// The table type for this row
    const TABLE: Table;

    /// Configure the direct insert with custom options (e.g., async insert settings).
    /// Default implementation returns the insert unchanged.
    fn configure_insert(insert: Insert<Self>) -> Insert<Self> {
        insert
    }

    /// Convert items to DataPlaneBatch for data plane requests
    fn to_data_plane_batch(items: Vec<Self>) -> DataPlaneBatch;
}

/// Trait for ClickHouse operations.
/// Implemented by CloudClickhouse (direct inserts) and DataPlaneClickhouse (via data plane).
#[async_trait]
pub trait ClickhouseTrait: Send + Sync {
    /// Insert a batch of items into ClickHouse.
    async fn insert_batch<T: ClickhouseInsertable>(
        &self,
        items: &[T],
        config: Option<&WorkspaceDeployment>,
    ) -> Result<()>;
}

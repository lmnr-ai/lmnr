//! Per-queue worker pool sizes. All consumed in `main.rs` when spinning up the
//! consumer. Signal/clustering counts are only read in `signals`-feature
//! builds, hence `allow(dead_code)` for OSS.

use super::NumEnv;

pub const NUM_SPANS: NumEnv<usize> = NumEnv::new("NUM_SPANS_WORKERS", 4);
pub const NUM_DATA_PLANE_SPANS: NumEnv<usize> = NumEnv::new("NUM_DATA_PLANE_SPANS_WORKERS", 0);
/// Consumers of `spans_pii_queue`. Their throughput is bounded by the
/// pii-redactor, so size them against its capacity, not span volume.
pub const NUM_PII_SPANS: NumEnv<usize> = NumEnv::new("NUM_PII_SPANS_WORKERS", 2);
pub const NUM_SPANS_INDEXER: NumEnv<usize> = NumEnv::new("NUM_SPANS_INDEXER_WORKERS", 4);
pub const NUM_BROWSER_EVENTS: NumEnv<usize> = NumEnv::new("NUM_BROWSER_EVENTS_WORKERS", 4);
pub const NUM_LOGS: NumEnv<usize> = NumEnv::new("NUM_LOGS_WORKERS", 4);
pub const NUM_REPORTS: NumEnv<usize> = NumEnv::new("NUM_REPORTS_WORKERS", 2);
pub const NUM_SP_VERSIONING: NumEnv<usize> = NumEnv::new("NUM_SP_VERSIONING_WORKERS", 2);
/// Flow workers (`llm::flow`), each with one call in flight to a `flow`
/// profile's model server. Needs RabbitMQ and a consumer connection.
pub const NUM_FLOW: NumEnv<u32> = NumEnv::new("NUM_FLOW_WORKERS", 0);
pub const NUM_SP_REGEX_EXTRACTION: NumEnv<usize> =
    NumEnv::new("NUM_SP_REGEX_EXTRACTION_WORKERS", 2);

pub const NUM_INPUT_EXTRACTION: NumEnv<usize> = NumEnv::new("NUM_INPUT_EXTRACTION_WORKERS", 2);
/// Separate from `NUM_INPUT_EXTRACTION` because an agent run takes minutes
/// while a per-trace extraction takes seconds — sharing one queue would block
/// the fast path behind the slow one.
pub const NUM_USER_TASK_REGEX: NumEnv<usize> = NumEnv::new("NUM_USER_TASK_REGEX_WORKERS", 2);

pub const NUM_NOTIFICATION: NumEnv<usize> = NumEnv::new("NUM_NOTIFICATION_WORKERS", 2);
pub const NUM_NOTIFICATION_DELIVERY: NumEnv<usize> =
    NumEnv::new("NUM_NOTIFICATION_DELIVERY_WORKERS", 2);

// Signals / clustering worker counts (read only under `feature = "signals"`).
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const NUM_CLUSTERING_BATCHING: NumEnv<usize> =
    NumEnv::new("NUM_CLUSTERING_BATCHING_WORKERS", 2);
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const NUM_CLUSTERING: NumEnv<usize> = NumEnv::new("NUM_CLUSTERING_WORKERS", 2);
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const NUM_SIGNAL_JOB_REALTIME: NumEnv<usize> =
    NumEnv::new("NUM_SIGNAL_JOB_REALTIME_WORKERS", 4);
/// Consumers of the signals agent's backfill lane (job runs). Separate from the
/// realtime workers so a large backfill scales on its own and never delays
/// trigger-based runs.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const NUM_SIGNAL_JOB_BACKFILL: NumEnv<usize> =
    NumEnv::new("NUM_SIGNAL_JOB_BACKFILL_WORKERS", 4);
/// Consumers of the admission gate in front of the signals agent. Its work is a
/// cache read plus at most one ClickHouse query, so these are far cheaper than
/// the realtime workers and scale independently of them.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const NUM_SIGNAL_ADMISSION: NumEnv<usize> = NumEnv::new("NUM_SIGNAL_ADMISSION_WORKERS", 4);

/// Cap on the backoff between worker connect retries (`worker/mod.rs`).
pub const CONNECT_BACKOFF_MAX_INTERVAL_SECS: NumEnv<u64> =
    NumEnv::new("WORKER_CONNECT_BACKOFF_MAX_INTERVAL_SECS", 10);

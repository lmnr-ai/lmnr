//! ClickHouse connection + insert tuning.

use super::{BoolEnv, NumEnv, StringEnv};

/// Required ClickHouse connection settings (no defaults — `expect()` at boot).
pub const URL: &str = "CLICKHOUSE_URL";
pub const USER: &str = "CLICKHOUSE_USER";
pub const PASSWORD: &str = "CLICKHOUSE_PASSWORD";
/// Read-only client credentials. Required when the read-only feature is on.
pub const RO_USER: &str = "CLICKHOUSE_RO_USER";
pub const RO_PASSWORD: &str = "CLICKHOUSE_RO_PASSWORD";

/// Cap (ms) for CH's adaptive `async_insert_busy_timeout` on the hot ingest
/// tables (`spans`, `traces_agg`, `traces_static`, `unique_content`). Stored as
/// a string because it's passed straight into a CH setting. Read once into a
/// `LazyLock` in `ch/mod.rs`.
pub const ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS: StringEnv =
    StringEnv::new("SPANS_CH_WAIT_FOR_ASYNC_INSERT_MS", "400");

/// Bounds the whole INSERT request task awaited by `Insert::end()`. `0`
/// disables the timeout entirely (handled in `ch/mod.rs`). Default 120 s.
pub const INSERT_TIMEOUT_SECS: NumEnv<u64> = NumEnv::new("CLICKHOUSE_INSERT_TIMEOUT_SECS", 120);

/// Whether browser-event inserts wait for the async insert to complete.
pub const BROWSER_EVENTS_WAIT_FOR_ASYNC_INSERT: BoolEnv =
    BoolEnv::new("BROWSER_EVENTS_CH_WAIT_FOR_ASYNC_INSERT", true);

/// A DEFAULT / TOOL / EXECUTOR / EVALUATOR / EVALUATION span's stored `input`
/// or `output` longer than this many bytes moves to `spans_large_io`, leaving
/// a preview in `spans` (`traces::large_io`). Matches the table's
/// `index_granularity_bytes` (migration 88), which keeps one row per granule.
pub const LARGE_PAYLOAD_THRESHOLD_BYTES: NumEnv<usize> =
    NumEnv::new("LARGE_PAYLOAD_THRESHOLD_BYTES", 102_400);

/// Upper bound, in bytes, on the JSON preview left in `spans` for an
/// offloaded field. Whole-trace readers (signals, the agent) see only this.
pub const LARGE_PAYLOAD_PREVIEW_BYTES: NumEnv<usize> =
    NumEnv::new("LARGE_PAYLOAD_PREVIEW_BYTES", 16_384);

/// Write every span batch to the per-trace tables (`trace_spans`,
/// `trace_content`) alongside `spans` / `unique_content`
/// (`trace_tables`, LAM-2620). Off: the producer skips the owner lookups and
/// the consumer writes only the legacy tables.
pub const TRACE_TABLES_WRITE_ENABLED: BoolEnv = BoolEnv::new("TRACE_TABLES_WRITE_ENABLED", false);

/// TTL of the `co:` content-owner stamps. A storage knob only: a longer TTL
/// lets later traces of a session reference content instead of storing it
/// again, at roughly 240 B of Redis per new content row per TTL window.
pub const TRACE_CONTENT_OWNER_TTL_SECS: NumEnv<u64> =
    NumEnv::new("TRACE_CONTENT_OWNER_TTL_SECS", 3600);

/// TTL of the `tn:` trace-new stamps behind `*_new_message_indices`. A span of
/// the same trace arriving after expiry marks old messages new again, so this
/// should outlast most agent runs; ~195 B of Redis per stamp per TTL window.
pub const DEDUP_TRACE_NEW_TTL_SECS: NumEnv<u64> = NumEnv::new("DEDUP_TRACE_NEW_TTL_SECS", 21_600);

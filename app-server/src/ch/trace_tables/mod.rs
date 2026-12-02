//! Per-trace storage (LAM-2620): `trace_spans`, `trace_content`,
//! `trace_first_inputs` (CH migration 90), plus the existing `spans_large_io`.
//!
//! Every table is keyed `(project_id, trace_id, …)`, partitioned by month on
//! `start_time`, and has a bloom filter on `trace_id`, so a read bounded by the
//! trace's time window touches only the parts that hold the trace. Content is
//! stored once per owner trace: the trace that first wrote it. A later trace of
//! the same session references the owner's row through its span's
//! `foreign_refs` instead of storing a copy.
//!
//! Writes ([`writer`]) run alongside `spans` / `unique_content` while
//! `TRACE_TABLES_WRITE_ENABLED` is on. Reads ([`reader`]) are the one Rust
//! resolver of these tables; nothing else parses `trace_content`.
//!
//! Redis is never the source of truth here: the `co:` owner stamps only save
//! storage, and the `tfi:` first-input stamps only skip writes. Any Redis
//! failure costs extra rows that ReplacingMergeTree collapses (within a trace)
//! or that stay as harmless duplicates (across traces).

pub mod first_inputs;
// First caller: the signals span source (`lmnr-private`).
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub mod reader;
pub mod writer;

use crate::features::{Feature, is_feature_enabled};

#[cfg(test)]
thread_local! {
    static FORCE_WRITES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn writes_enabled() -> bool {
    #[cfg(test)]
    if FORCE_WRITES.with(std::cell::Cell::get) {
        return true;
    }
    is_feature_enabled(Feature::TraceTablesWrite)
}

/// Turns writes on or off for the calling thread; `#[tokio::test]` runs the
/// whole test on one thread, so it never leaks into tests running in parallel.
#[cfg(test)]
pub fn force_writes_in_this_thread(enabled: bool) {
    FORCE_WRITES.with(|force| force.set(enabled));
}

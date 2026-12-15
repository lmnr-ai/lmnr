use crate::env::NumEnv;

/// Traces an import copies when the request names no `maxTraces`. A request
/// may ask for any number: the estimate shows the size first.
pub const DEFAULT_TRACES: NumEnv<usize> = NumEnv::new("TRACE_IMPORT_DEFAULT_TRACES", 1_000);

/// Root traces discovery reads from the source before it stops and picks from
/// what it has seen, unless the import asks for more. Sources list newest
/// first, so on a project larger than this the pick covers only its most
/// recent traces.
pub const MAX_SCANNED_TRACES: NumEnv<usize> =
    NumEnv::new("TRACE_IMPORT_MAX_SCANNED_TRACES", 100_000);

/// Consumers of `trace_imports_queue` per replica. Each holds one source
/// connection, so this also bounds the concurrent requests an import makes to
/// the source (sources rate-limit per key).
pub const NUM_WORKERS: NumEnv<usize> = NumEnv::new("NUM_TRACE_IMPORT_WORKERS", 2);

/// Traces per copy message. One worker copies a message's traces one after
/// another, so this trades parallelism for fewer source-client rebuilds.
pub const COPY_BATCH_SIZE: NumEnv<usize> = NumEnv::new("TRACE_IMPORT_COPY_BATCH_SIZE", 10);

/// How often each replica fails stalled copies, re-publishes lost messages
/// and completes finished imports.
pub const SWEEP_INTERVAL_SECS: NumEnv<u64> = NumEnv::new("TRACE_IMPORT_SWEEP_INTERVAL_SECS", 5);

/// A trace whose copy started this long ago and never finished (a crashed
/// worker) is marked failed. Discovery and pending copies untouched for this
/// long have their messages re-published.
pub const STUCK_TIMEOUT_SECS: NumEnv<u64> = NumEnv::new("TRACE_IMPORT_STUCK_TIMEOUT_SECS", 900);

/// Traces fetched from the source to estimate an import's size.
pub const ESTIMATE_SAMPLE_TRACES: NumEnv<usize> =
    NumEnv::new("TRACE_IMPORT_ESTIMATE_SAMPLE_TRACES", 3);

/// Most spans one imported trace may have. A larger trace is marked failed
/// rather than copied, since a single trace that size would dominate the
/// import's data usage.
pub const MAX_SPANS_PER_TRACE: NumEnv<usize> =
    NumEnv::new("TRACE_IMPORT_MAX_SPANS_PER_TRACE", 10_000);

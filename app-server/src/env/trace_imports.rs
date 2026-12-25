use crate::env::NumEnv;

/// Traces an import copies when the request names no `maxTraces`.
pub const DEFAULT_TRACES: NumEnv<usize> = NumEnv::new("TRACE_IMPORT_DEFAULT_TRACES", 1_000);

/// Root trace ids one discovery lists and holds in memory before picking, and
/// so the most `maxTraces` a request may ask for. A resource bound, not a
/// usage one: the estimate shows the size first. Sources list newest first,
/// so on a project larger than this the pick covers only its newest traces.
pub const MAX_TRACES: NumEnv<usize> = NumEnv::new("TRACE_IMPORT_MAX_TRACES", 100_000);

/// Consumers of `trace_imports_queue` per replica. Each holds one source
/// connection, so this also bounds the concurrent requests an import makes to
/// the source (sources rate-limit per key).
pub const NUM_WORKERS: NumEnv<usize> = NumEnv::new("NUM_TRACE_IMPORT_WORKERS", 2);

/// Traces per copy message. One worker copies a message's traces one after
/// another, so this trades parallelism for fewer source-client rebuilds.
pub const COPY_BATCH_SIZE: NumEnv<usize> = NumEnv::new("TRACE_IMPORT_COPY_BATCH_SIZE", 10);

/// How often each replica fails traces stuck mid-publish and completes the
/// imports they held open. Imports normally complete with their last copy
/// message; the sweep only covers workers that died.
pub const SWEEP_INTERVAL_SECS: NumEnv<u64> = NumEnv::new("TRACE_IMPORT_SWEEP_INTERVAL_SECS", 60);

/// A trace whose publish started this long ago and never finished (a crashed
/// worker) is marked failed.
pub const STUCK_TIMEOUT_SECS: NumEnv<u64> = NumEnv::new("TRACE_IMPORT_STUCK_TIMEOUT_SECS", 900);

/// Traces fetched from the source to estimate an import's size.
pub const ESTIMATE_SAMPLE_TRACES: NumEnv<usize> =
    NumEnv::new("TRACE_IMPORT_ESTIMATE_SAMPLE_TRACES", 3);

/// Most spans one imported trace may have. A larger trace is marked failed
/// rather than copied, since a single trace that size would dominate the
/// import's data usage.
pub const MAX_SPANS_PER_TRACE: NumEnv<usize> =
    NumEnv::new("TRACE_IMPORT_MAX_SPANS_PER_TRACE", 10_000);

/// Max body of a trajectory upload. A finished trajectory arrives in one
/// request, so it gets more room than `HTTP_PAYLOAD_LIMIT`. Default 25 MB.
pub const TRAJECTORY_PAYLOAD_LIMIT: NumEnv<usize> =
    NumEnv::new("TRAJECTORY_PAYLOAD_LIMIT", 26_214_400);

/// Most input an uploaded trajectory's LLM calls may add up to. Each call's
/// input repeats the history before it, and may go over the queue in full, so a
/// small file can cost a lot of traffic and Redis lookups. Default 256 MB.
pub const MAX_EXPANDED_TRAJECTORY_BYTES: NumEnv<u64> =
    NumEnv::new("TRAJECTORY_MAX_EXPANDED_BYTES", 268_435_456);

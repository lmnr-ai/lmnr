//! Content dedup seen-mark TTLs (`traces/dedup`). Read once into `LazyLock`s.

use super::NumEnv;

/// TTL of `s2:` storage seen-marks. Longer than `tn:` because a session spans
/// many traces: every expiry re-inserts the session's repeated history into
/// `unique_content` and `trajectory_content`.
pub const STORAGE_SEEN_TTL_SECONDS: NumEnv<u64> =
    NumEnv::new("DEDUP_STORAGE_SEEN_TTL_SECONDS", 6 * 3600);

/// TTL of `tn:` trace-new seen-marks.
pub const TRACE_NEW_TTL_SECONDS: NumEnv<u64> = NumEnv::new("DEDUP_TRACE_NEW_TTL_SECONDS", 3 * 3600);

//! Project API key authentication (`api/utils.rs`) and the scope check (`auth::scope`).

use super::{BoolEnv, NumEnv};

/// Off: the scope check only logs where it disagrees with the surface rule it replaces
/// (ingest-only keys reach ingestion only), and the surface rule decides. Turn on once that
/// log stays empty.
pub const SCOPES_ENFORCED: BoolEnv = BoolEnv::new("AUTH_SCOPES_ENFORCED", false);

/// Resolution of `project_api_keys.last_used_at`: at most one write per key per
/// interval. Read via [`last_used_interval_secs`].
const LAST_USED_INTERVAL_SECS: NumEnv<u64> =
    NumEnv::new("PROJECT_API_KEY_LAST_USED_INTERVAL_SECS", 300);

/// At least 1: Redis rejects `SET … EX 0`, and a failed claim skips the write, so
/// 0 would silently stop recording.
pub fn last_used_interval_secs() -> u64 {
    LAST_USED_INTERVAL_SECS.clamp(1, u64::MAX)
}

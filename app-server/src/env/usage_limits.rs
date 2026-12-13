//! Workspace usage metering and limits.

use super::NumEnv;

/// Lifetime of a seeded `workspace_signal_cost` counter. Increments never
/// extend it, so this bounds how long counter drift survives before the next
/// read re-seeds from ClickHouse, and how often each workspace runs that query.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub const WORKSPACE_SIGNAL_COST_TTL_SECONDS: NumEnv<u64> =
    NumEnv::new("WORKSPACE_SIGNAL_COST_TTL_SECONDS", 60 * 60);

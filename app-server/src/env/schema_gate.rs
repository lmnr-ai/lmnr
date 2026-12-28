//! Latest frontend migrations this build expects (see `schema_gate`). Baked into
//! the self-hosted EE image by CI; 0 (unset) skips that database's check.

use super::NumEnv;

/// `when` (epoch ms) of the last entry in `frontend/lib/db/migrations/meta/_journal.json`,
/// which drizzle stores as `__drizzle_migrations.created_at`.
pub const POSTGRES_MIGRATION: NumEnv<i64> = NumEnv::new("SCHEMA_GATE_POSTGRES_MIGRATION", 0);
/// Highest numeric prefix in `frontend/lib/clickhouse/migrations/`, stored as `_migrations.version`.
pub const CLICKHOUSE_MIGRATION: NumEnv<u32> = NumEnv::new("SCHEMA_GATE_CLICKHOUSE_MIGRATION", 0);

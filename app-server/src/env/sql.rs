//! Read-only SQL query (`/v1/sql`) execution guards. Both are passed straight
//! into CH settings, so they're modeled as strings.

use super::{BoolEnv, NumEnv, StringEnv};

/// `signal()` in SQL (`Feature::SqlSignal`). Laminar Cloud only: it also needs
/// `LAMINAR_CLOUD`, so self-hosted deployments never offer it.
pub const SIGNAL_ENABLED: BoolEnv = BoolEnv::new("SQL_SIGNAL_ENABLED", false);

/// `max_execution_time` for ad-hoc SQL queries, in seconds.
pub const MAX_EXECUTION_TIME: StringEnv = StringEnv::new("SQL_QUERY_MAX_EXECUTION_TIME", "120");
/// `max_result_bytes` for ad-hoc SQL queries. Default 512 MB.
pub const MAX_RESULT_BYTES: StringEnv = StringEnv::new("SQL_QUERY_MAX_RESULT_BYTES", "536870912");
/// `max_memory_usage` (bytes) for public/CLI ad-hoc SQL queries — the per-query
/// memory ceiling that protects ClickHouse from OOM-inducing scans. Applied only
/// to internet-facing traffic, never the trusted frontend. Default `0` =
/// unlimited, so self-hosters are unrestricted unless they opt in; cloud sets a
/// concrete cap (e.g. a few GB) via env.
pub const MAX_MEMORY_USAGE: StringEnv = StringEnv::new("SQL_QUERY_MAX_MEMORY_USAGE", "0");
// TODO: find more fine-grained controls for this
/// `min_bytes_to_use_direct_io` forces the query to directly read from disk
/// skipping the page cache if the number of bytes to read exceeds
/// the value. Default `0` = no enforcement.
///
/// Large reads may cause huge chunks of data to be read via OS page cache.
/// An offending repeated query from API may cause significant slowdown to the
/// rest of the read paths if the page cache is busy serving API requests.
/// This setting is a kill switch to re-route offending API queries to read
/// directly from disk, thus greatly slowing them down, but unblocking the
/// rest of critical functionality. Reference:
/// https://presentations.clickhouse.com/2021-meetup53/optimizations/?full#13
pub const MIN_BYTES_TO_USE_DIRECT_IO: StringEnv =
    StringEnv::new("SQL_QUERY_MIN_BYTES_TO_USE_DIRECT_IO", "0");

/// `query_plan_max_limit_for_lazy_materialization` — largest `LIMIT` for which
/// ClickHouse defers reading columns used neither for filtering nor sorting
/// until after `ORDER BY ... LIMIT` picks the rows.
///
/// The default is ClickHouse's own since 25.12, so it can only ever raise a
/// server's ceiling; a smaller value would silently disable the optimisation for
/// larger `LIMIT`s. `0` skips both lazy materialization settings, required
/// before 25.4 where they do not exist and an unknown setting fails the query.
pub const MAX_LIMIT_FOR_LAZY_MATERIALIZATION: NumEnv<u64> =
    NumEnv::new("SQL_QUERY_MAX_LIMIT_FOR_LAZY_MATERIALIZATION", 10000);

/// Whether the read-only SQL client sends `use_skip_indexes_if_final = 1` and
/// [`SKIP_INDEXES_IF_FINAL_EXACT_MODE`] with every query. `false` sends neither,
/// leaving the server's defaults; required before ClickHouse 25.5, where exact
/// mode does not exist and an unknown setting fails the query.
pub const SKIP_INDEXES_IF_FINAL: BoolEnv = BoolEnv::new("SQL_QUERY_SKIP_INDEXES_IF_FINAL", true);

/// `use_skip_indexes_if_final_exact_mode` for the read-only SQL client. Exact
/// mode keeps `FINAL` reads correct when a skip-indexed column differs between
/// versions of a row, by
/// adding every granule of other parts that overlaps a match in the sort key; with
/// many parts that is most of the table. Turning it off is only safe while every
/// skip index reachable through a `FINAL` view is on a column identical across
/// versions. Today `clusters.parent_id` is not (it is set once, after creation).
pub const SKIP_INDEXES_IF_FINAL_EXACT_MODE: BoolEnv =
    BoolEnv::new("SQL_QUERY_SKIP_INDEXES_IF_FINAL_EXACT_MODE", true);

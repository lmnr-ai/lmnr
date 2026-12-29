//! The public API. [`routes::configure`] is the one route tree: `main.rs` mounts it on `/v1`
//! and, for CLI versions that hardcode the older prefix, on `/v1/cli`. Ingestion and
//! `/v1/mcp` accept other credentials, so `main.rs` registers them on their own.

// Its code lives only in the enterprise repo.
#[cfg(feature = "signals")]
pub mod agent;
pub mod alerts;
pub mod browser_sessions;
pub mod dashboards;
pub mod datasets;
pub mod datasets_v2;
pub mod debugger;
pub mod evals;
pub mod hosted_evals;
pub mod labeling_queues;
pub mod llm_profiles;
pub mod logs;
pub mod mcp;
pub mod metrics;
pub mod payload;
pub mod projects;
pub mod rollouts;
pub mod routes;
pub mod rystic;
pub mod signals;
pub mod spans;
pub mod sql;
pub mod table_views;
pub mod tag;
pub mod traces;
pub mod traces_metadata;
pub mod trajectories;

//! Threshold and percent-change alerts on a project's traffic, cost, tokens and
//! LLM calls, read from the per-minute span rollup, alerts on new and
//! escalating error groups, and alerts on what is unusual for the time of day. See
//! `docs/internal/metric-alerts.md`.

pub mod cadence;
pub mod engine;
pub mod error_groups;
pub mod ingestion;
pub mod message;
pub mod preview;
pub mod query;
pub mod rule;
pub mod scheduler;
pub mod series;
pub mod store;
pub mod usual;

#[cfg(test)]
mod engine_tests;

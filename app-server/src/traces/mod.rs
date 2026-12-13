pub mod consumer;
pub mod data_plane_consumer;
pub mod dedup;
pub mod grpc_service;
pub mod input_extraction;
pub mod large_io;
pub mod metadata;
pub mod openrouter;
pub mod opentelemetry_json;
#[cfg(feature = "signals")]
pub mod previews;
pub mod processor;
#[cfg(test)]
mod processor_tests;
pub mod producer;
pub mod prompt_hash;
pub mod provider;
pub mod rate_limit;
pub mod realtime;
#[cfg(feature = "signals")]
pub mod sampling;
pub mod sp_versioning;
pub mod span_attributes;
pub mod spans;
pub mod static_sp_extraction;
pub mod stream_consumer;
pub mod utils;

pub const OBSERVATIONS_QUEUE: &str = "observations_queue";
pub const OBSERVATIONS_EXCHANGE: &str = "observations_exchange";
pub const OBSERVATIONS_ROUTING_KEY: &str = "observations_routing_key";

pub const SPANS_DATA_PLANE_QUEUE: &str = "spans_data_plane_queue";
pub const SPANS_DATA_PLANE_EXCHANGE: &str = "spans_data_plane_exchange";
pub const SPANS_DATA_PLANE_ROUTING_KEY: &str = "spans_data_plane_routing_key";

/// Spans of projects with PII redaction on, so the redactor RPC only holds
/// back those projects (`producer::uses_pii_lane`).
pub const SPANS_PII_QUEUE: &str = "spans_pii_queue";
pub const SPANS_PII_EXCHANGE: &str = "spans_pii_exchange";
pub const SPANS_PII_ROUTING_KEY: &str = "spans_pii_routing_key";

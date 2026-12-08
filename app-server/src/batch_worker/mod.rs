pub mod config;
pub mod message_handler;
pub mod worker;
pub mod worker_pool;

use serde::Serialize;

/// Batch Worker type enumeration
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum BatchWorkerType {
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    ClusteringBatching,
    BrowserEvents,
    AuditEvents,
    Spans,
    DataPlaneSpans,
    PiiSpans,
}

impl std::fmt::Display for BatchWorkerType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BatchWorkerType::ClusteringBatching => write!(f, "clustering_batch"),
            BatchWorkerType::BrowserEvents => write!(f, "browser_events"),
            BatchWorkerType::AuditEvents => write!(f, "audit_events"),
            BatchWorkerType::Spans => write!(f, "spans"),
            BatchWorkerType::DataPlaneSpans => write!(f, "data_plane_spans"),
            BatchWorkerType::PiiSpans => write!(f, "pii_spans"),
        }
    }
}

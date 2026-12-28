//! Trace imports: copy a project's existing traces out of another
//! observability tool into Laminar.
//!
//! A source connector (`source.rs`) lists traces and converts them to
//! [`trace::ImportedTrace`]; everything else is shared by every source:
//! picking traces and the import's lifecycle (`worker.rs`, `sweep.rs`), and
//! `sink.rs`, which writes converted traces through normal ingestion. Design
//! notes: `docs/internal/trace-imports.md`.

pub mod atif;
pub mod attributes;
pub mod braintrust;
pub mod db;
pub mod ids;
pub mod langfuse;
pub mod langsmith;
pub mod messages;
pub mod routes;
pub mod service;
pub mod sink;
pub mod source;
pub mod sweep;
pub mod trace;
pub mod worker;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::mq::{MessageQueue, MessageQueueTrait};

pub const TRACE_IMPORTS_QUEUE: &str = "trace_imports_queue";
pub const TRACE_IMPORTS_EXCHANGE: &str = "trace_imports_exchange";
pub const TRACE_IMPORTS_ROUTING_KEY: &str = "trace_imports_routing_key";

/// Stamped on every imported span, so imported traces can be told apart from
/// live ones (e.g. by processing that should only react to new traffic).
pub const IMPORT_ID_ATTRIBUTE: &str = "lmnr.import.id";

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportMessage {
    /// Pick the source's traces to copy and fan out copy messages.
    Discover { project_id: Uuid, import_id: Uuid },
    Copy {
        project_id: Uuid,
        import_id: Uuid,
        source_trace_ids: Vec<String>,
    },
}

pub async fn publish(queue: &Arc<MessageQueue>, message: &ImportMessage) -> anyhow::Result<()> {
    queue
        .publish(
            &serde_json::to_vec(message)?,
            TRACE_IMPORTS_EXCHANGE,
            TRACE_IMPORTS_ROUTING_KEY,
            None,
        )
        .await
}

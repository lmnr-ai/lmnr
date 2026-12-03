//! The queue's wire format, and wiring the transport and workers at boot.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::{FlowProfile, FlowTransport, rpc, worker};
use crate::{cache::Cache, db::DB, env, llm::profiles::LlmProfileStore, mq::MessageQueue};

/// Published to through the default exchange.
pub const FLOW_REQUESTS_QUEUE: &str = "flow_requests";

/// A call on the queue. The deadline is absolute so a worker can drop a call
/// whose caller has already given up.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct FlowRequest {
    pub(super) profile: FlowProfile,
    pub(super) body: serde_json::Value,
    pub(super) affinity_key: Option<String>,
    pub(super) deadline_ms: i64,
}

/// The model server's answer, error statuses included.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct FlowResponse {
    pub(super) status: u16,
    pub(super) body: String,
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// The transport `flow` profiles' calls take: RabbitMQ's direct reply-to on
/// this process's publisher connection. `None` without RabbitMQ.
pub fn transport(queue: &MessageQueue) -> Option<Arc<dyn FlowTransport>> {
    let MessageQueue::Rabbit(rabbit) = queue else {
        return None;
    };
    Some(Arc::new(rpc::FlowRpc::new(
        rabbit.publisher_connection().clone(),
    )))
}

/// Starts `NUM_FLOW_WORKERS` workers on this pod. They stop on `shutdown` and
/// are tracked by `tasks`, so a call in progress finishes before the process
/// exits.
pub fn start_workers(
    queue: &MessageQueue,
    db: Arc<DB>,
    cache: Arc<Cache>,
    shutdown: CancellationToken,
    tasks: &TaskTracker,
) {
    let count = env::workers::NUM_FLOW.get();
    if count == 0 {
        return;
    }
    let MessageQueue::Rabbit(rabbit) = queue else {
        log::error!("NUM_FLOW_WORKERS is set but RabbitMQ is not in use; no flow workers");
        return;
    };
    let Some(connection) = rabbit.consumer_connection() else {
        log::error!(
            "NUM_FLOW_WORKERS is set but this pod has no consumer connection; no flow workers"
        );
        return;
    };
    let profiles = Arc::new(LlmProfileStore::new(db, cache));
    for _ in 0..count {
        tasks.spawn(worker::run(
            connection.clone(),
            profiles.clone(),
            shutdown.clone(),
        ));
    }
    log::info!("[FLOW] Started {count} workers");
}

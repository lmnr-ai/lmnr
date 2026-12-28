//! The queue's wire format, and starting the workers at boot.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::worker;
use crate::{cache::Cache, env, llm::LlmClient, mq::MessageQueue};

/// Published to through the default exchange.
pub const FLOW_REQUESTS_QUEUE: &str = "flow_requests";

/// A call on the queue. The deadline is absolute so a worker can drop a call
/// whose caller has already given up. The worker derives the routing key from
/// the body (`affinity`).
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct FlowRequest {
    pub(super) body: serde_json::Value,
    pub(super) deadline_ms: i64,
    #[serde(default)]
    pub(super) endpoint: FlowEndpoint,
}

/// Which model-server endpoint a call goes to. Both run on the same container and share its
/// engine slots, so they share the queue's priority order and in-flight cap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowEndpoint {
    /// A Chat Completions body, sent with the `flow` route's model.
    #[default]
    ChatCompletions,
    /// A `/v1/decide` body, sent as built: it names its own model.
    Decide,
}

impl FlowEndpoint {
    /// The path after the profile's base URL, which ends in `/v1`.
    pub(super) fn path(self) -> &'static str {
        match self {
            FlowEndpoint::ChatCompletions => "/chat/completions",
            FlowEndpoint::Decide => "/decide",
        }
    }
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

/// Starts `NUM_FLOW_WORKERS` workers on this pod. They call the model server
/// through `llm` (the `flow` feature route) and keep the traces' routing moves
/// in `cache`. They stop on `shutdown` and are tracked by `tasks`, so a call in
/// progress finishes before the process exits.
pub fn start_workers(
    queue: &MessageQueue,
    llm: Option<Arc<LlmClient>>,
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
    let Some(llm) = llm else {
        log::error!("NUM_FLOW_WORKERS is set but this pod has no LLM client; no flow workers");
        return;
    };
    for _ in 0..count {
        tasks.spawn(worker::run(
            connection.clone(),
            llm.clone(),
            cache.clone(),
            shutdown.clone(),
        ));
    }
    log::info!("[FLOW] Started {count} workers");
}

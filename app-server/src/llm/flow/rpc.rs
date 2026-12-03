//! The caller side: a flow call is a direct reply-to request on
//! `flow_requests` (`RabbitMQ::request`).

use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;

use super::{
    FlowProfile, FlowSource,
    queue::{FLOW_REQUESTS_QUEUE, FlowRequest, FlowResponse, now_ms},
};
use crate::{
    env,
    llm::{ProviderError, ProviderResult, openai::client::RawResponse},
    mq::MessageQueue,
};

/// Sends one call through the flow queue. The model server's error statuses
/// come back as replies; only a call that couldn't be queued, or whose reply
/// was lost, is an error.
pub(super) async fn call(
    queue: &MessageQueue,
    profile: FlowProfile,
    body: serde_json::Value,
    affinity_key: Option<String>,
    source: FlowSource,
) -> ProviderResult<RawResponse> {
    let MessageQueue::Rabbit(rabbit) = queue else {
        return Err(ProviderError::ConfigError(
            "flow profiles need RabbitMQ".to_string(),
        ));
    };
    // Queue wait plus the call, the same budget as a direct LLM call.
    let deadline = Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get());
    let deadline_at = Instant::now() + deadline;
    let payload = serde_json::to_vec(&FlowRequest {
        profile,
        body,
        affinity_key,
        deadline_ms: now_ms() + deadline.as_millis() as i64,
    })
    .map_err(|e| ProviderError::RequestError(format!("flow call did not encode: {e}")))?;

    let reply = tokio::time::timeout_at(
        deadline_at,
        rabbit.request(
            FLOW_REQUESTS_QUEUE,
            &payload,
            source.priority(),
            deadline_at,
        ),
    )
    .await;
    match reply {
        Err(_) => Ok(deadline_exceeded(source, deadline)),
        Ok(Err(e)) => Err(ProviderError::RequestError(format!(
            "flow call failed: {e:#}"
        ))),
        Ok(Ok(reply)) => {
            let reply: FlowResponse = serde_json::from_slice(&reply)
                .map_err(|e| ProviderError::ParseError(format!("undecodable flow reply: {e}")))?;
            Ok(RawResponse {
                status: reply.status,
                body: reply.body.into(),
            })
        }
    }
}

/// A deadline is answered like an upstream gateway timeout: a retryable 504.
fn deadline_exceeded(source: FlowSource, deadline: Duration) -> RawResponse {
    let body = json!({
        "error": {
            "message": format!(
                "No reply from the flow queue within the {}s {source:?} deadline",
                deadline.as_secs()
            ),
            "type": "timeout",
            "code": "flow_deadline_exceeded",
        }
    });
    RawResponse {
        status: 504,
        body: body.to_string().into(),
    }
}

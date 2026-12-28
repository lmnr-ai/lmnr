//! The flow queue: calls for `flow` LLM profiles go through one RabbitMQ
//! queue, `flow_requests`, served by priority, and a fixed number of workers
//! call the model server.
//!
//! - Callers: a feature routed to a `flow` profile gets a [`FlowClient`],
//!   called like any other provider's client. It publishes each call with its
//!   priority and deadline, and waits for the reply on RabbitMQ's direct
//!   reply-to (`rpc`, `RabbitMQ::request`).
//! - Workers: `NUM_FLOW_WORKERS` per pod (prefetch 1, so one call in flight
//!   each). A worker's call is the `flow` feature: it resolves that route
//!   (global rows only) to a Chat Completions profile, sends the body with the
//!   route's model (plus, with `FLOW_AFFINITY_ENABLED`, a routing key read
//!   from the body's trace, `affinity`), and replies (`worker`). A full
//!   container's 429 moves the trace to a new key, kept in the cache so the
//!   run's next steps follow it; a 429 never reaches the caller.
//! - The model server's own autoscaler sizes the replicas. The workers across
//!   pods cap the calls in flight; the backlog waits in the queue, in priority
//!   order.

mod affinity;
mod queue;
mod rpc;
mod worker;

use std::sync::Arc;

use super::{
    LanguageModelClient, ProviderError, ProviderResult,
    models::{ProviderRequest, ProviderResponse},
    openai::{
        OpenAIError,
        client::RawResponse,
        conversions::{parse_openai_response, provider_request_to_openai_body},
    },
};
use crate::mq::MessageQueue;

/// Signals' internal tracing records the key as `trace_hash`.
#[cfg_attr(not(feature = "signals"), allow(unused_imports))]
pub use affinity::{trace_hash, trace_hash_of_request};
pub use queue::{FLOW_REQUESTS_QUEUE, FlowEndpoint, start_workers};

/// The priority of a chat call that names none: the level a quorum queue gives a
/// message without one. Callers rank themselves against it on
/// `ProviderRequest::flow_priority`; `call_raw` and `decide` take theirs directly.
pub const DEFAULT_PRIORITY: u8 = 4;

/// A `flow` profile's client: its calls go through the flow queue.
#[derive(Clone)]
pub struct FlowClient {
    queue: Arc<MessageQueue>,
}

impl FlowClient {
    pub fn new(queue: Arc<MessageQueue>) -> Self {
        Self { queue }
    }

    /// Sends a caller-built Chat Completions body and returns the upstream
    /// status and body unparsed. For proxying.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub async fn call_raw(
        &self,
        body: serde_json::Value,
        priority: u8,
    ) -> ProviderResult<RawResponse> {
        rpc::call(&self.queue, body, FlowEndpoint::ChatCompletions, priority).await
    }

    /// Sends a `/v1/decide` body and returns the upstream status and body unparsed.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub async fn decide(
        &self,
        body: serde_json::Value,
        priority: u8,
    ) -> ProviderResult<RawResponse> {
        rpc::call(&self.queue, body, FlowEndpoint::Decide, priority).await
    }
}

impl LanguageModelClient for FlowClient {
    async fn generate_content(
        &self,
        model: &str,
        request: &ProviderRequest,
    ) -> ProviderResult<ProviderResponse> {
        let body = provider_request_to_openai_body(model, request);
        let reply = rpc::call(
            &self.queue,
            body,
            FlowEndpoint::ChatCompletions,
            request.flow_priority.unwrap_or(DEFAULT_PRIORITY),
        )
        .await?;
        parse_reply(reply)
    }
}

/// The model server's reply as a provider response: a non-2xx status is an
/// `ApiError` with that status, so it keeps its retryability.
fn parse_reply(reply: RawResponse) -> ProviderResult<ProviderResponse> {
    if !(200..300).contains(&reply.status) {
        let text = String::from_utf8_lossy(&reply.body).into_owned();
        return Err(OpenAIError::ApiError {
            status_code: reply.status,
            message: text,
            code: None,
        }
        .into());
    }
    let value = serde_json::from_slice(&reply.body)
        .map_err(|e| ProviderError::ParseError(e.to_string()))?;
    parse_openai_response(value).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, body: &'static str) -> RawResponse {
        RawResponse {
            status,
            body: body.into(),
        }
    }

    #[test]
    fn a_success_reply_is_parsed() {
        let response = parse_reply(reply(
            200,
            r#"{"choices":[{"message":{"role":"assistant","content":"pong"}}]}"#,
        ))
        .unwrap();
        let text = response.candidates.unwrap()[0]
            .content
            .as_ref()
            .unwrap()
            .parts
            .as_ref()
            .unwrap()[0]
            .text
            .clone();
        assert_eq!(text.as_deref(), Some("pong"));
    }

    #[test]
    fn an_error_reply_keeps_the_upstream_status_and_retryability() {
        let error = parse_reply(reply(
            429,
            r#"{"error":{"message":"busy","code":"rate_limit"}}"#,
        ))
        .unwrap_err();
        assert!(matches!(
            error,
            ProviderError::ApiError {
                status_code: 429,
                ..
            }
        ));
        assert!(error.is_retryable());
        assert!(
            !parse_reply(reply(400, "bad request"))
                .unwrap_err()
                .is_retryable()
        );
    }
}

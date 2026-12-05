//! The flow queue: calls for `flow` LLM profiles go through one RabbitMQ
//! queue, `flow_requests`, served by priority, and a fixed number of workers
//! call the model server.
//!
//! - Callers: a feature routed to a `flow` profile gets a [`FlowClient`],
//!   called like any other provider's client. It publishes each call with its
//!   source's priority and deadline, and waits for the reply on RabbitMQ's
//!   direct reply-to (`rpc`, `RabbitMQ::request`).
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

use serde::{Deserialize, Serialize};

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
pub use queue::{FLOW_REQUESTS_QUEUE, start_workers};

/// Where a call comes from, which sets its priority.
/// Only realtime calls are made outside `signals`-feature builds.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlowSource {
    Gateway,
    Realtime,
    Backfill,
}

impl FlowSource {
    /// AMQP priority on the flow queue (quorum queues serve it strictly).
    /// Gateway and realtime calls share one band, in arrival order.
    pub fn priority(self) -> u8 {
        match self {
            FlowSource::Gateway | FlowSource::Realtime => 4,
            FlowSource::Backfill => 1,
        }
    }
}

tokio::task_local! {
    /// Set around a call by callers that know its source.
    pub static FLOW_SOURCE: FlowSource;
}

/// The source set by [`FLOW_SOURCE`]; realtime when unset.
fn current_source() -> FlowSource {
    FLOW_SOURCE
        .try_with(|source| *source)
        .unwrap_or(FlowSource::Realtime)
}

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
        source: FlowSource,
    ) -> ProviderResult<RawResponse> {
        rpc::call(&self.queue, body, source).await
    }
}

impl LanguageModelClient for FlowClient {
    async fn generate_content(
        &self,
        model: &str,
        request: &ProviderRequest,
    ) -> ProviderResult<ProviderResponse> {
        let body = provider_request_to_openai_body(model, request);
        let reply = rpc::call(&self.queue, body, current_source()).await?;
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

    #[tokio::test]
    async fn the_source_defaults_to_realtime() {
        assert_eq!(current_source(), FlowSource::Realtime);
        let scoped = FLOW_SOURCE
            .scope(FlowSource::Backfill, async { current_source() })
            .await;
        assert_eq!(scoped, FlowSource::Backfill);
    }

    #[test]
    fn gateway_and_realtime_outrank_backfill() {
        assert_eq!(
            FlowSource::Gateway.priority(),
            FlowSource::Realtime.priority()
        );
        assert!(FlowSource::Realtime.priority() > FlowSource::Backfill.priority());
    }
}

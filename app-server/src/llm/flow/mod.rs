//! The flow queue: calls for `flow` LLM profiles go through one RabbitMQ
//! queue, `flow_requests`, served by priority, and a fixed number of workers
//! call the profile's model server.
//!
//! - Callers: a `flow` profile resolves to a [`FlowClient`], called like any
//!   other provider's client. It publishes each call with the profile, its
//!   source's priority and deadline, and waits for the reply on direct
//!   reply-to (`rpc`).
//! - Workers: `NUM_FLOW_WORKERS` per pod (prefetch 1, so one call in flight
//!   each). A worker loads the call's profile, calls its model server with the
//!   profile's own URL, key and headers, and replies (`worker`).
//! - The model server's own autoscaler sizes the replicas. The workers across
//!   pods cap the calls in flight; the backlog waits in the queue, in priority
//!   order.

mod queue;
mod rpc;
mod worker;

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    LanguageModelClient, ProviderError, ProviderResult,
    models::{ProviderRequest, ProviderResponse},
    openai::{
        api_error,
        client::RawResponse,
        conversions::{parse_openai_response, provider_request_to_openai_body},
    },
};
use crate::env;

pub use queue::{FLOW_REQUESTS_QUEUE, start_workers, transport};

/// Where a call comes from. The source alone sets its priority and deadline.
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
    pub fn priority(self) -> u8 {
        match self {
            FlowSource::Gateway => 6,
            FlowSource::Realtime => 4,
            FlowSource::Backfill => 1,
        }
    }

    /// Queue wait plus the call. The existing LLM timeouts, so callers keep the
    /// budgets they had when they called the model directly.
    pub fn deadline(self) -> Duration {
        match self {
            FlowSource::Gateway => Duration::from_secs(120),
            FlowSource::Realtime => Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get()),
            FlowSource::Backfill => Duration::from_secs(env::llm::FLEX_LLM_TIMEOUT_SECS.get()),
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

/// The LLM profile a call is for: the worker that takes it calls that
/// profile's model server, with the profile's own URL, key and headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowProfile {
    pub workspace_id: Uuid,
    pub profile_id: Uuid,
}

/// Carries a call to the model and back. A transport error is the call's
/// error; an upstream error status comes back as a reply.
#[async_trait]
pub trait FlowTransport: Send + Sync {
    async fn call(
        &self,
        profile: FlowProfile,
        body: serde_json::Value,
        affinity_key: Option<String>,
        source: FlowSource,
    ) -> ProviderResult<RawResponse>;
}

/// A profile's client when its calls go through the flow queue.
#[derive(Clone)]
pub struct FlowClient {
    transport: Arc<dyn FlowTransport>,
    profile: FlowProfile,
}

impl FlowClient {
    pub fn new(transport: Arc<dyn FlowTransport>, profile: FlowProfile) -> Self {
        Self { transport, profile }
    }

    /// Sends a caller-built Chat Completions body and returns the upstream
    /// status and body unparsed. For proxying.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub async fn call_raw(
        &self,
        body: serde_json::Value,
        affinity_key: Option<String>,
        source: FlowSource,
    ) -> ProviderResult<RawResponse> {
        self.transport
            .call(self.profile, body, affinity_key, source)
            .await
    }
}

impl LanguageModelClient for FlowClient {
    async fn generate_content(
        &self,
        model: &str,
        request: &ProviderRequest,
    ) -> ProviderResult<ProviderResponse> {
        let body = provider_request_to_openai_body(model, request);
        let reply = self
            .transport
            .call(
                self.profile,
                body,
                request.affinity_key.clone(),
                current_source(),
            )
            .await?;
        if !(200..300).contains(&reply.status) {
            let text = String::from_utf8_lossy(&reply.body).into_owned();
            return Err(api_error(reply.status, text).into());
        }
        let value = serde_json::from_slice(&reply.body)
            .map_err(|e| ProviderError::ParseError(e.to_string()))?;
        parse_openai_response(value).map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::llm::{
        LlmRoute,
        models::{ProviderContent, ProviderPart},
    };

    /// Answers every call with a fixed reply and records what it was sent.
    struct FixedReply {
        status: u16,
        body: &'static str,
        seen: Mutex<Vec<(Option<String>, FlowSource)>>,
    }

    #[async_trait]
    impl FlowTransport for FixedReply {
        async fn call(
            &self,
            profile: FlowProfile,
            body: serde_json::Value,
            affinity_key: Option<String>,
            source: FlowSource,
        ) -> ProviderResult<RawResponse> {
            assert_eq!(profile, PROFILE);
            assert_eq!(body["model"], "flow-1.5");
            self.seen.lock().unwrap().push((affinity_key, source));
            Ok(RawResponse {
                status: self.status,
                body: self.body.into(),
            })
        }
    }

    const PROFILE: FlowProfile = FlowProfile {
        workspace_id: Uuid::from_u128(1),
        profile_id: Uuid::from_u128(2),
    };

    fn flow_client(status: u16, body: &'static str) -> (FlowClient, Arc<FixedReply>) {
        let transport = Arc::new(FixedReply {
            status,
            body,
            seen: Mutex::new(Vec::new()),
        });
        (FlowClient::new(transport.clone(), PROFILE), transport)
    }

    fn request() -> ProviderRequest {
        ProviderRequest {
            contents: vec![ProviderContent {
                role: Some("user".to_string()),
                parts: Some(vec![ProviderPart {
                    text: Some("ping".to_string()),
                    ..Default::default()
                }]),
            }],
            system_instruction: None,
            tools: None,
            generation_config: None,
            service_tier: None,
            affinity_key: Some("run-1".to_string()),
            route: LlmRoute::default(),
        }
    }

    #[tokio::test]
    async fn a_success_reply_is_parsed_and_the_source_defaults_to_realtime() {
        let (client, transport) = flow_client(
            200,
            r#"{"choices":[{"message":{"role":"assistant","content":"pong"}}]}"#,
        );
        let response = client
            .generate_content("flow-1.5", &request())
            .await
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

        FLOW_SOURCE
            .scope(
                FlowSource::Backfill,
                client.generate_content("flow-1.5", &request()),
            )
            .await
            .unwrap();
        assert_eq!(
            *transport.seen.lock().unwrap(),
            [
                (Some("run-1".to_string()), FlowSource::Realtime),
                (Some("run-1".to_string()), FlowSource::Backfill),
            ]
        );
    }

    #[tokio::test]
    async fn an_error_reply_keeps_the_upstream_status_and_retryability() {
        let (client, _) = flow_client(429, r#"{"error":{"message":"busy","code":"rate_limit"}}"#);
        let error = client
            .generate_content("flow-1.5", &request())
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            ProviderError::ApiError {
                status_code: 429,
                ..
            }
        ));
        assert!(error.is_retryable());

        let (client, _) = flow_client(400, "bad request");
        assert!(
            !client
                .generate_content("flow-1.5", &request())
                .await
                .unwrap_err()
                .is_retryable()
        );
    }

    #[test]
    fn gateway_outranks_realtime_outranks_backfill() {
        assert!(FlowSource::Gateway.priority() > FlowSource::Realtime.priority());
        assert!(FlowSource::Realtime.priority() > FlowSource::Backfill.priority());
    }
}

#![cfg_attr(not(feature = "signals"), allow(dead_code))]

//! Claude on Azure AI Foundry. Azure serves Anthropic models on the native
//! Messages API at `{endpoint}/anthropic/v1/messages` — the OpenAI-shaped routes
//! the sibling `azure_chat_completions` / `azure_responses` providers use 404 on a
//! Claude deployment — so the wire format here is Bedrock's InvokeModel body,
//! which is the Anthropic Messages body, sent over plain HTTP.

use std::time::Duration;

use serde_json::Value;
use thiserror::Error;

use crate::env;
use crate::llm::{
    LanguageModelClient, ProviderError, ProviderResult, azure,
    bedrock::{build_request_body, parse_response_body},
    default_headers_from_env,
    models::{ProviderRequest, ProviderResponse},
};

/// Azure pins the Anthropic API version with a header; the `anthropic_version`
/// body field is Bedrock-only.
const ANTHROPIC_VERSION: &str = "2023-06-01";

/// `api-key` 401s against the Anthropic route in practice despite the docs listing
/// it — `x-api-key` is the one that works. (`Authorization: Bearer` is Entra ID.)
/// Note the OpenAI-shaped `azure_*` providers take the opposite header.
const AUTH_HEADER: &str = "x-api-key";

/// Host for the `anthropic` LLM profile provider; `send` appends `/v1/messages`.
pub(crate) const ANTHROPIC_API_URL: &str = "https://api.anthropic.com";

#[derive(Debug, Error)]
pub enum AzureAnthropicError {
    #[error("Request failed: {0}")]
    RequestError(#[from] reqwest::Error),
    #[error("Failed to parse response: {0}")]
    ParseError(#[from] serde_json::Error),
    #[error("Configuration error: {0}")]
    ConfigError(String),
    #[error("Azure Anthropic API error ({status_code}): {message}")]
    ApiError { status_code: u16, message: String },
}

impl From<AzureAnthropicError> for ProviderError {
    fn from(e: AzureAnthropicError) -> Self {
        match e {
            AzureAnthropicError::RequestError(e) => {
                ProviderError::RequestError(super::format_error_chain(&e))
            }
            AzureAnthropicError::ParseError(e) => ProviderError::ParseError(e.to_string()),
            AzureAnthropicError::ConfigError(s) => ProviderError::ConfigError(s),
            AzureAnthropicError::ApiError {
                status_code,
                message,
            } => ProviderError::ApiError {
                status_code,
                message,
                retryable: status_code == 429 || status_code >= 500,
                resource_exhausted: status_code == 429,
            },
        }
    }
}

type AzureAnthropicResult<T> = Result<T, AzureAnthropicError>;

/// The `/anthropic` root that serves `/v1/messages`.
fn anthropic_base_url() -> AzureAnthropicResult<String> {
    let root = azure::resource_root().map_err(AzureAnthropicError::ConfigError)?;
    Ok(format!("{root}/anthropic"))
}

/// Anthropic provider backed by an Azure AI Foundry deployment. `model` is the
/// deployment name, so the model-capability gates in `build_request_body`
/// (adaptive thinking, dropped sampling params) only fire when the deployment
/// is named after the model — which is Azure's own default.
#[derive(Clone)]
pub struct AzureAnthropicClient {
    client: reqwest::Client,
    api_key: String,
    api_base_url: String,
}

impl AzureAnthropicClient {
    pub fn new() -> ProviderResult<Self> {
        Self::build().map_err(Into::into)
    }

    fn build() -> AzureAnthropicResult<Self> {
        let api_key = std::env::var(env::llm::API_KEY).map_err(|_| {
            AzureAnthropicError::ConfigError("LLM_API_KEY environment variable not set".to_string())
        })?;
        let api_base_url = anthropic_base_url()?;
        let default_headers =
            default_headers_from_env().map_err(AzureAnthropicError::ConfigError)?;
        Self::with_config(api_key, api_base_url, default_headers)
    }

    /// Build from explicit values (LLM profiles). `resource_root` is the Foundry
    /// host root; `/anthropic` is appended here.
    pub(crate) fn with_resource_root(api_key: String, resource_root: &str) -> ProviderResult<Self> {
        let api_base_url = format!("{}/anthropic", resource_root.trim_end_matches('/'));
        Self::with_config(api_key, api_base_url, reqwest::header::HeaderMap::new())
            .map_err(Into::into)
    }

    /// Anthropic's own API: same Messages body, `x-api-key` and `anthropic-version`
    /// headers as the Azure route, so the client is shared. `/v1/messages` is
    /// appended per request, hence the bare host.
    pub(crate) fn direct(api_key: String) -> ProviderResult<Self> {
        Self::with_config(
            api_key,
            ANTHROPIC_API_URL.to_string(),
            reqwest::header::HeaderMap::new(),
        )
        .map_err(Into::into)
    }

    /// [`Self::direct`] at another host serving Anthropic's API (a recording
    /// proxy); the clustering replay harness's `anthropic` provider.
    #[cfg(test)]
    pub(crate) fn direct_at(api_key: String, base_url: &str) -> ProviderResult<Self> {
        Self::with_config(
            api_key,
            base_url.trim_end_matches('/').to_string(),
            reqwest::header::HeaderMap::new(),
        )
        .map_err(Into::into)
    }

    fn with_config(
        api_key: String,
        api_base_url: String,
        default_headers: reqwest::header::HeaderMap,
    ) -> AzureAnthropicResult<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get()))
            .default_headers(default_headers)
            .build()
            .map_err(|e| {
                AzureAnthropicError::ConfigError(format!("Failed to build HTTP client: {e}"))
            })?;

        Ok(Self {
            client,
            api_key,
            api_base_url,
        })
    }

    pub fn api_base_url(&self) -> &str {
        &self.api_base_url
    }

    fn body_for(&self, model: &str, request: &ProviderRequest) -> ProviderResult<Value> {
        let mut body = build_request_body(model, request)?;
        if let Some(obj) = body.as_object_mut() {
            obj.remove("anthropic_version");
            obj.insert("model".to_string(), Value::String(model.to_string()));
        }
        Ok(body)
    }

    async fn send(&self, body: &Value) -> AzureAnthropicResult<reqwest::Response> {
        let response = self
            .client
            .post(format!("{}/v1/messages", self.api_base_url))
            .header(AUTH_HEADER, &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("Content-Type", "application/json")
            .json(body)
            .send()
            .await?;

        let status = response.status();
        if !status.is_success() {
            let error_text = response.text().await.unwrap_or_default();
            let message = serde_json::from_str::<Value>(&error_text)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or(error_text);
            return Err(AzureAnthropicError::ApiError {
                status_code: status.as_u16(),
                message,
            });
        }

        Ok(response)
    }
}

impl LanguageModelClient for AzureAnthropicClient {
    async fn generate_content(
        &self,
        model: &str,
        request: &ProviderRequest,
    ) -> ProviderResult<ProviderResponse> {
        let body = self.body_for(model, request)?;
        let response = self.send(&body).await.map_err(ProviderError::from)?;
        let response_json: Value = response.json().await.map_err(AzureAnthropicError::from)?;

        Ok(parse_response_body(model, &response_json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::LlmRoute;
    use crate::llm::models::{ProviderContent, ProviderPart};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// `send` appends `/v1/messages`, so every accepted endpoint form has to come
    /// back as the bare `/anthropic` root.
    #[test]
    fn anthropic_base_url_resolves_to_the_anthropic_root() {
        for (resource_id, base_url) in [
            ("my-resource", ""),
            ("", "https://my-resource.services.ai.azure.com/"),
            ("", "https://my-resource.services.ai.azure.com/anthropic"),
            (
                "",
                "https://my-resource.services.ai.azure.com/anthropic/v1/",
            ),
        ] {
            let resolved = crate::llm::with_env_vars(
                &[
                    (env::llm::AZURE_RESOURCE_ID, resource_id),
                    (env::llm::AZURE_BASE_URL, base_url),
                ],
                || anthropic_base_url().unwrap(),
            );
            assert_eq!(
                resolved, "https://my-resource.services.ai.azure.com/anthropic",
                "{resource_id} / {base_url}"
            );
        }
    }

    fn text_request(text: &str) -> ProviderRequest {
        ProviderRequest {
            contents: vec![ProviderContent {
                role: Some("user".to_string()),
                parts: Some(vec![ProviderPart {
                    text: Some(text.to_string()),
                    ..Default::default()
                }]),
            }],
            system_instruction: None,
            tools: None,
            generation_config: None,
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        }
    }

    /// The client resolves its endpoint and auth from env at construction time,
    /// so the only way to cover that wiring is to set the vars.
    #[tokio::test]
    async fn posts_anthropic_messages_with_api_key_header() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/anthropic/v1/messages"))
            .and(header(AUTH_HEADER, "azure-test-key"))
            .and(header("anthropic-version", ANTHROPIC_VERSION))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "pong"}],
                "stop_reason": "end_turn",
                "usage": {"input_tokens": 3, "output_tokens": 1},
            })))
            .mount(&server)
            .await;

        // Endpoint pasted with the version segment already on it — the route must
        // still come out as a single `/anthropic/v1/messages`.
        let client = crate::llm::with_env_vars(
            &[
                (env::llm::API_KEY, "azure-test-key"),
                (
                    env::llm::AZURE_BASE_URL,
                    &format!("{}/anthropic/v1", server.uri()),
                ),
            ],
            || AzureAnthropicClient::new().unwrap(),
        );

        let response = client
            .generate_content("my-deployment", &text_request("ping"))
            .await
            .unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body: Value = requests[0].body_json().unwrap();
        assert_eq!(body["model"], "my-deployment");
        assert!(
            body.get("anthropic_version").is_none(),
            "the bedrock-only body field must not reach Azure"
        );
        assert_eq!(body["messages"][0]["content"][0]["text"], "ping");
        assert_eq!(
            response.candidates.unwrap()[0]
                .content
                .as_ref()
                .unwrap()
                .parts
                .as_ref()
                .unwrap()[0]
                .text
                .as_deref(),
            Some("pong")
        );
    }
}

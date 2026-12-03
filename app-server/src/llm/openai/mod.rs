#![cfg_attr(not(feature = "signals"), allow(dead_code))]

pub mod client;
pub mod conversions;

pub use client::OpenAIClient;

use crate::env;
use crate::llm::{default_headers_from_env, models::ProviderRequest};
use reqwest::header::HeaderName;
use serde_json::Value;
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum OpenAIError {
    #[error("Request failed: {0}")]
    RequestError(#[from] reqwest::Error),

    #[error("Failed to parse response: {0}")]
    ParseError(#[from] serde_json::Error),

    #[error("Configuration error: {0}")]
    ConfigError(String),

    #[error("OpenAI API error ({status_code}): {message}")]
    ApiError {
        status_code: u16,
        message: String,
        /// The body's `error.code`, falling back to `error.type`.
        code: Option<String>,
    },
}

/// 429 codes for a spent balance or a hit spend/usage limit, which will not
/// clear on retry (https://developers.openai.com/api/docs/guides/error-codes).
const QUOTA_EXHAUSTED_CODES: &[&str] = &[
    "insufficient_quota",
    "credit_balance_exhausted",
    "organization_spend_limit_exceeded",
    "project_spend_limit_exceeded",
    "organization_usage_limit_exceeded",
];

/// A 429 that is a quota or billing limit, not a rate limit. The message checks
/// cover bodies that arrive without a code.
fn is_quota_exhausted(status_code: u16, code: Option<&str>, message: &str) -> bool {
    if status_code != 429 {
        return false;
    }
    if code.is_some_and(|c| QUOTA_EXHAUSTED_CODES.contains(&c)) {
        return true;
    }
    let message = message.to_ascii_lowercase();
    message.contains("no credits remaining") || message.contains("exceeded your current quota")
}

impl OpenAIError {
    pub fn config<S: Into<String>>(msg: S) -> Self {
        OpenAIError::ConfigError(msg.into())
    }
}

impl From<OpenAIError> for super::ProviderError {
    fn from(e: OpenAIError) -> Self {
        match e {
            OpenAIError::RequestError(e) => {
                super::ProviderError::RequestError(super::format_error_chain(&e))
            }
            OpenAIError::ParseError(e) => super::ProviderError::ParseError(e.to_string()),
            OpenAIError::ConfigError(s) => super::ProviderError::ConfigError(s),
            OpenAIError::ApiError {
                status_code,
                message,
                code,
            } => {
                let retryable = (status_code == 429 || status_code >= 500)
                    && !is_quota_exhausted(status_code, code.as_deref(), &message);
                let resource_exhausted = status_code == 429;
                super::ProviderError::ApiError {
                    status_code,
                    message,
                    retryable,
                    resource_exhausted,
                }
            }
        }
    }
}

pub type OpenAIResult<T> = Result<T, OpenAIError>;

/// Which OpenAI-compatible endpoint a client talks to. Azure speaks the same wire
/// format but derives its base URL from the resource name and authenticates with
/// an `api-key` header instead of `Authorization: Bearer`.
#[derive(Clone, Copy)]
pub(super) enum OpenAIFlavor {
    OpenAI,
    Azure,
}

/// Shared HTTP setup for the OpenAI-compatible clients (Chat Completions and
/// Responses). Both read the same `LLM_API_KEY` and build an identically
/// configured `reqwest::Client`; the base URL and auth depend on the flavor.
pub(super) struct OpenAIHttpConfig {
    pub client: reqwest::Client,
    pub api_key: String,
    pub api_base_url: String,
    pub api_version: Option<String>,
    pub flavor: OpenAIFlavor,
    pub affinity_header: Option<HeaderName>,
}

pub(super) fn build_http_config(flavor: OpenAIFlavor) -> OpenAIResult<OpenAIHttpConfig> {
    let api_key = std::env::var(env::llm::API_KEY)
        .map_err(|_| OpenAIError::config("LLM_API_KEY environment variable not set"))?;

    let (api_base_url, api_version) = match flavor {
        OpenAIFlavor::OpenAI => {
            let raw_base_url = non_empty_env(env::llm::BASE_URL)
                .unwrap_or_else(|| "https://api.openai.com/v1".to_string());
            (raw_base_url.trim_end_matches('/').to_string(), None)
        }
        OpenAIFlavor::Azure => (
            azure_openai_base_url()?,
            non_empty_env(env::llm::AZURE_API_VERSION),
        ),
    };
    let default_headers = default_headers_from_env().map_err(OpenAIError::config)?;
    let affinity_header = affinity_header_from_env()?;

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get()))
        .default_headers(default_headers)
        .build()
        .map_err(|e| OpenAIError::config(format!("Failed to build HTTP client: {}", e)))?;

    Ok(OpenAIHttpConfig {
        client,
        api_key,
        api_base_url,
        api_version,
        flavor,
        affinity_header,
    })
}

/// Explicit (non-env) inputs for an OpenAI-compatible client, e.g. from an LLM profile.
pub(crate) struct OpenAIExplicitConfig {
    pub api_key: String,
    /// Root the API-shape path is appended to (`/chat/completions`, `/responses`).
    pub api_base_url: String,
    pub api_version: Option<String>,
    pub default_headers: reqwest::header::HeaderMap,
    pub azure: bool,
}

pub(super) fn build_http_config_from(
    config: OpenAIExplicitConfig,
) -> OpenAIResult<OpenAIHttpConfig> {
    let affinity_header = affinity_header_from_env()?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get()))
        .default_headers(config.default_headers)
        .build()
        .map_err(|e| OpenAIError::config(format!("Failed to build HTTP client: {}", e)))?;

    Ok(OpenAIHttpConfig {
        client,
        api_key: config.api_key,
        api_base_url: config.api_base_url.trim_end_matches('/').to_string(),
        api_version: config.api_version.filter(|v| !v.trim().is_empty()),
        flavor: if config.azure {
            OpenAIFlavor::Azure
        } else {
            OpenAIFlavor::OpenAI
        },
        affinity_header,
    })
}

/// `LLM_AFFINITY_HEADER`, validated once per client.
fn affinity_header_from_env() -> OpenAIResult<Option<HeaderName>> {
    non_empty_env(env::llm::AFFINITY_HEADER)
        .map(|name| {
            HeaderName::from_bytes(name.as_bytes()).map_err(|e| {
                OpenAIError::config(format!("Invalid {}: {e}", env::llm::AFFINITY_HEADER))
            })
        })
        .transpose()
}

/// The affinity header for `request`: sent only when both the client's header
/// name and the request's key are set.
pub(super) fn affinity_for<'a>(
    header: &'a Option<HeaderName>,
    request: &'a ProviderRequest,
) -> Option<(&'a HeaderName, &'a str)> {
    header.as_ref().zip(request.affinity_key.as_deref())
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The `/openai/v1` route, which serves both `/chat/completions` and `/responses`.
fn azure_openai_base_url() -> OpenAIResult<String> {
    let root = super::azure::resource_root().map_err(OpenAIError::config)?;
    Ok(format!("{root}/openai/v1"))
}

pub(super) fn endpoint_url(base_url: &str, path: &str, api_version: Option<&str>) -> String {
    match api_version {
        Some(version) => format!("{base_url}{path}?api-version={version}"),
        None => format!("{base_url}{path}"),
    }
}

/// POST a JSON body to an OpenAI-compatible endpoint. On a non-success status,
/// extracts the provider's `error.message` and returns an `ApiError`; otherwise
/// hands back the raw response for the caller to read as text or a byte stream.
pub(super) async fn send_openai_request(
    client: &reqwest::Client,
    flavor: OpenAIFlavor,
    api_key: &str,
    url: &str,
    body: &Value,
    affinity: Option<(&HeaderName, &str)>,
) -> OpenAIResult<reqwest::Response> {
    let response = post_openai_request(client, flavor, api_key, url, body, affinity, None).await?;

    let status = response.status();
    if !status.is_success() {
        let error_text = response.text().await.unwrap_or_default();
        return Err(api_error(status.as_u16(), error_text));
    }

    Ok(response)
}

/// The `ApiError` for a non-success response, with the provider's
/// `error.message` and `error.code` when the body carries them.
pub(crate) fn api_error(status_code: u16, error_text: String) -> OpenAIError {
    let error = serde_json::from_str::<Value>(&error_text)
        .ok()
        .and_then(|mut v| v.get_mut("error").map(Value::take));
    let field = |name: &str| {
        error
            .as_ref()
            .and_then(|e| e.get(name))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    let code = field("code").or_else(|| field("type"));
    let message = field("message").unwrap_or(error_text);
    OpenAIError::ApiError {
        status_code,
        message,
        code,
    }
}

/// Sends the request with the flavor's auth and returns the response whatever
/// its status. `timeout` replaces the client's `LLM_HTTP_TIMEOUT_SECS` for this
/// request.
pub(super) async fn post_openai_request(
    client: &reqwest::Client,
    flavor: OpenAIFlavor,
    api_key: &str,
    url: &str,
    body: &Value,
    affinity: Option<(&HeaderName, &str)>,
    timeout: Option<Duration>,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut request = match flavor {
        OpenAIFlavor::OpenAI => client
            .post(url)
            .header("Authorization", format!("Bearer {api_key}")),
        OpenAIFlavor::Azure => client.post(url).header("api-key", api_key),
    };
    if let Some((name, key)) = affinity {
        request = request.header(name, key);
    }
    if let Some(timeout) = timeout {
        request = request.timeout(timeout);
    }
    request
        .header("Content-Type", "application/json")
        .json(body)
        .send()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider_error(
        status_code: u16,
        message: &str,
        code: Option<&str>,
    ) -> super::super::ProviderError {
        OpenAIError::ApiError {
            status_code,
            message: message.to_string(),
            code: code.map(str::to_string),
        }
        .into()
    }

    #[test]
    fn quota_and_spend_limit_429s_are_not_retryable() {
        for code in QUOTA_EXHAUSTED_CODES {
            assert!(
                !provider_error(429, "anything", Some(code)).is_retryable(),
                "{code} must not be retried"
            );
        }
        let no_credits = "You have no credits remaining. Add credits to continue using the API at https://platform.openai.com/settings/organization/billing/";
        assert!(!provider_error(429, no_credits, None).is_retryable());
        let over_quota = "You exceeded your current quota, please check your plan.";
        assert!(!provider_error(429, over_quota, None).is_retryable());
    }

    #[test]
    fn rate_limit_429_and_5xx_stay_retryable() {
        let rate_limited = provider_error(429, "Rate limit reached", Some("rate_limit_exceeded"));
        assert!(rate_limited.is_retryable());
        assert!(provider_error(500, "server error", None).is_retryable());
        // The quota codes only mean "spent" on a 429.
        assert!(provider_error(503, "x", Some("insufficient_quota")).is_retryable());
        assert!(!provider_error(400, "bad request", None).is_retryable());
    }

    /// Every accepted endpoint form has to land on the one v1 route, whether the
    /// resource id or a pasted base URL is what's configured.
    #[test]
    fn azure_openai_base_url_resolves_to_the_v1_route() {
        for (resource_id, base_url) in [
            ("my-resource", ""),
            ("", "https://my-resource.services.ai.azure.com/"),
            ("", "https://my-resource.services.ai.azure.com/openai"),
            ("", "https://my-resource.services.ai.azure.com/openai/v1"),
        ] {
            let resolved = crate::llm::with_env_vars(
                &[
                    (env::llm::AZURE_RESOURCE_ID, resource_id),
                    (env::llm::AZURE_BASE_URL, base_url),
                ],
                || azure_openai_base_url().unwrap(),
            );
            assert_eq!(
                resolved, "https://my-resource.services.ai.azure.com/openai/v1",
                "{resource_id} / {base_url}"
            );
        }
    }

    #[test]
    fn endpoint_url_appends_api_version_when_set() {
        let base = "https://my-resource.services.ai.azure.com/openai/v1";
        assert_eq!(
            endpoint_url(base, "/chat/completions", None),
            format!("{base}/chat/completions")
        );
        assert_eq!(
            endpoint_url(base, "/responses", Some("preview")),
            format!("{base}/responses?api-version=preview")
        );
    }
}

#![cfg_attr(not(feature = "signals"), allow(dead_code))]

use super::{GeminiError, GenerateContentRequest, GenerateContentResponse};
use crate::env;
use crate::llm::{
    LanguageModelClient, ProviderResult, default_headers_from_env,
    models::{ProviderRequest, ProviderResponse},
};
use std::time::Duration;

#[derive(Clone)]
pub struct GeminiClient {
    client: reqwest::Client,
    api_key: String,
    api_base_url: String,
}

pub type GeminiResult<T> = Result<T, GeminiError>;

impl GeminiClient {
    pub fn new() -> GeminiResult<Self> {
        let api_key = std::env::var(env::llm::API_KEY)
            .map_err(|_| GeminiError::config("LLM_API_KEY environment variable not set"))?;

        let raw_base_url = std::env::var(env::llm::BASE_URL)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "https://generativelanguage.googleapis.com/v1beta".to_string());
        let default_headers = default_headers_from_env().map_err(GeminiError::config)?;
        Self::with_config(api_key, &raw_base_url, default_headers)
    }

    /// Build from explicit values (LLM profiles) instead of env.
    pub(crate) fn with_api_key(api_key: String) -> GeminiResult<Self> {
        Self::with_config(
            api_key,
            "https://generativelanguage.googleapis.com/v1beta",
            reqwest::header::HeaderMap::new(),
        )
    }

    fn with_config(
        api_key: String,
        raw_base_url: &str,
        default_headers: reqwest::header::HeaderMap,
    ) -> GeminiResult<Self> {
        let api_base_url = raw_base_url.trim_end_matches('/').to_string();

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(env::llm::HTTP_TIMEOUT_SECS.get()))
            .default_headers(default_headers)
            .build()
            .map_err(|e| GeminiError::config(format!("Failed to build HTTP client: {}", e)))?;

        Ok(Self {
            client,
            api_key,
            api_base_url,
        })
    }

    pub fn api_base_url(&self) -> &str {
        &self.api_base_url
    }

    pub async fn generate_content(
        &self,
        model: &str,
        request: &GenerateContentRequest,
    ) -> GeminiResult<GenerateContentResponse> {
        let url = format!("{}/models/{}:generateContent", self.api_base_url, model);

        let response = self
            .client
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .header("Content-Type", "application/json")
            .json(request)
            .send()
            .await?;

        let status = response.status();

        if !status.is_success() {
            let error_text = response.text().await.unwrap_or_default();
            return Err(GeminiError::from_response(status.as_u16(), error_text));
        }

        let response_text = response.text().await?;

        let generate_response: GenerateContentResponse = serde_json::from_str(&response_text)?;

        Ok(generate_response)
    }
}

impl LanguageModelClient for GeminiClient {
    async fn generate_content(
        &self,
        model: &str,
        request: &ProviderRequest,
    ) -> ProviderResult<ProviderResponse> {
        let res = self.generate_content(model, &request.into()).await?;
        Ok(res.into())
    }
}

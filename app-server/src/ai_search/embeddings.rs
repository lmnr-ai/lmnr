//! OpenAI-compatible `/embeddings` client. Vectors come back L2-normalized, so
//! `dotProduct` in ClickHouse is cosine similarity whatever the provider returns.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::env;

#[derive(Debug, thiserror::Error)]
pub enum EmbeddingError {
    /// Rate limits, 5xx and network errors: worth retrying.
    #[error("transient embedding error: {0}")]
    Transient(anyhow::Error),
    #[error("embedding error: {0}")]
    Permanent(anyhow::Error),
}

#[derive(Clone)]
pub struct EmbeddingClient {
    http: reqwest::Client,
    url: String,
    api_key: String,
    pub model: String,
    pub dimensions: u32,
    batch_size: usize,
}

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a [String],
    dimensions: u32,
    encoding_format: &'static str,
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    data: Vec<EmbeddingData>,
}

#[derive(Deserialize)]
struct EmbeddingData {
    index: usize,
    embedding: Vec<f32>,
}

impl EmbeddingClient {
    /// `None` without `TRAJECTORY_EMBEDDINGS_API_KEY`.
    pub fn from_env() -> Option<Self> {
        let api_key = env::optional_string(env::ai_search::EMBEDDINGS_API_KEY)?;
        let base_url = env::ai_search::EMBEDDINGS_BASE_URL.get();
        Some(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build()
                .unwrap_or_default(),
            url: format!("{}/embeddings", base_url.trim_end_matches('/')),
            api_key,
            model: env::ai_search::EMBEDDINGS_MODEL.get(),
            dimensions: env::ai_search::EMBEDDINGS_DIMENSIONS.get(),
            batch_size: env::ai_search::EMBEDDINGS_BATCH_SIZE.get().max(1),
        })
    }

    /// One vector per input, in order. Inputs must be non-empty.
    pub async fn embed(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        let mut out = Vec::with_capacity(inputs.len());
        for chunk in inputs.chunks(self.batch_size) {
            out.extend(self.embed_chunk(chunk).await?);
        }
        Ok(out)
    }

    async fn embed_chunk(&self, inputs: &[String]) -> Result<Vec<Vec<f32>>, EmbeddingError> {
        let response = self
            .http
            .post(&self.url)
            .bearer_auth(&self.api_key)
            .json(&EmbeddingRequest {
                model: &self.model,
                input: inputs,
                dimensions: self.dimensions,
                encoding_format: "float",
            })
            .send()
            .await
            .map_err(|e| EmbeddingError::Transient(e.into()))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let error = anyhow::anyhow!("embeddings API returned {status}: {body}");
            return Err(if status.as_u16() == 429 || status.is_server_error() {
                EmbeddingError::Transient(error)
            } else {
                EmbeddingError::Permanent(error)
            });
        }

        let mut body: EmbeddingResponse = response
            .json()
            .await
            .map_err(|e| EmbeddingError::Transient(e.into()))?;
        if body.data.len() != inputs.len() {
            return Err(EmbeddingError::Permanent(anyhow::anyhow!(
                "embeddings API returned {} vectors for {} inputs",
                body.data.len(),
                inputs.len()
            )));
        }
        body.data.sort_by_key(|d| d.index);
        Ok(body
            .data
            .into_iter()
            .map(|d| normalize(d.embedding))
            .collect())
    }
}

fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalize_scales_to_unit_length_and_keeps_zero_vectors() {
        let v = normalize(vec![3.0, 4.0]);
        assert!((v[0] - 0.6).abs() < 1e-6 && (v[1] - 0.8).abs() < 1e-6);
        assert_eq!(normalize(vec![0.0, 0.0]), vec![0.0, 0.0]);
    }
}

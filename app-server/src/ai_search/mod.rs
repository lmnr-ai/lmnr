//! AI search (LAM-2669): every agent step in `trajectory_content` carries an
//! embedding, and a question is answered by embedding it and scoring the
//! project's steps against it. Two surfaces share `search`: the traces /
//! sessions "AI search" (`routes::ai_search`) and SQL `ask()`
//! (`query_engine::ask`). See `docs/internal/ai-search.md`.

pub mod backfill;
pub mod embeddings;
pub mod search;
pub mod step_text;
pub mod worker;

use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};

use crate::{
    ch::trajectory_content::CHTrajectoryContent,
    env,
    mq::{MessageQueue, MessageQueueTrait, utils::mq_max_payload},
};
use embeddings::EmbeddingClient;

pub const TRAJECTORY_EMBEDDINGS_QUEUE: &str = "trajectory_embeddings_queue";
pub const TRAJECTORY_EMBEDDINGS_EXCHANGE: &str = "trajectory_embeddings_exchange";
pub const TRAJECTORY_EMBEDDINGS_ROUTING_KEY: &str = "trajectory_embeddings_routing_key";

/// Read once, like `TRAJECTORY_CONTENT_WRITE_ENABLED`. Writing also needs the
/// embedding client, so the publisher checks both.
pub static EMBEDDINGS_ENABLED: LazyLock<bool> = LazyLock::new(|| {
    env::ai_search::EMBEDDINGS_ENABLED.get()
        && env::optional_string(env::ai_search::EMBEDDINGS_API_KEY).is_some()
});

/// Rows to embed. Each carries the full row, because the embedded copy
/// replaces the original in place (same key, same `ver`; last insert wins).
#[derive(Serialize, Deserialize)]
pub struct TrajectoryEmbeddingMessage {
    pub rows: Vec<CHTrajectoryContent>,
}

/// Everything a search needs; `None` in app state when no embedding API key
/// is configured.
pub struct AiSearch {
    pub embeddings: EmbeddingClient,
    pub clickhouse: clickhouse::Client,
    caches: search::SearchCaches,
}

impl AiSearch {
    pub fn from_env(clickhouse: clickhouse::Client) -> Option<Arc<Self>> {
        EmbeddingClient::from_env().map(|embeddings| {
            Arc::new(Self {
                embeddings,
                clickhouse,
                caches: search::SearchCaches::default(),
            })
        })
    }
}

/// Queue the step rows of a written `trajectory_content` batch for embedding.
/// Best effort: a failed publish leaves those steps unsearchable until a
/// backfill, and never fails the span batch.
pub async fn publish_for_embedding(rows: &[CHTrajectoryContent], queue: &MessageQueue) {
    let steps: Vec<CHTrajectoryContent> = rows
        .iter()
        .filter(|r| step_text::is_step(r.role))
        .cloned()
        .collect();
    if let Err(e) = publish_rows(steps, queue).await {
        log::error!("Failed to publish trajectory rows for embedding: {:?}", e);
    }
}

/// Split into messages under the queue's payload limit; a single row over it is dropped.
pub async fn publish_rows(
    rows: Vec<CHTrajectoryContent>,
    queue: &MessageQueue,
) -> anyhow::Result<()> {
    // Content dominates the payload; half the limit leaves room for the JSON overhead.
    let budget = mq_max_payload() / 2;
    let mut chunk = Vec::new();
    let mut chunk_bytes = 0;
    for row in rows {
        let row_bytes = row.content.len() + 256;
        if !chunk.is_empty() && chunk_bytes + row_bytes > budget {
            publish_chunk(std::mem::take(&mut chunk), queue).await?;
            chunk_bytes = 0;
        }
        chunk_bytes += row_bytes;
        chunk.push(row);
    }
    if !chunk.is_empty() {
        publish_chunk(chunk, queue).await?;
    }
    Ok(())
}

async fn publish_chunk(rows: Vec<CHTrajectoryContent>, queue: &MessageQueue) -> anyhow::Result<()> {
    let payload = serde_json::to_vec(&TrajectoryEmbeddingMessage { rows })?;
    if payload.len() >= mq_max_payload() {
        log::warn!(
            "Dropping trajectory embedding message of {} bytes: over the queue payload limit",
            payload.len()
        );
        return Ok(());
    }
    queue
        .publish(
            &payload,
            TRAJECTORY_EMBEDDINGS_EXCHANGE,
            TRAJECTORY_EMBEDDINGS_ROUTING_KEY,
            None,
        )
        .await
}

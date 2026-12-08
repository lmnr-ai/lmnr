//! AI search (LAM-2669): every finished trace carries one embedding in
//! `trace_embeddings`, of its `trajectory_content` messages compressed to a
//! token budget (`trace_text`). A trace is finished when the project's
//! trace-end trigger fires (`trigger`). A question is answered by embedding it
//! and scoring the project's traces against it. Two surfaces share `search`:
//! the traces / sessions "AI search" (`routes::ai_search`) and SQL `ask()`
//! (`query_engine::ask`). See `docs/internal/ai-search.md`.

pub mod backfill;
pub mod embeddings;
pub mod search;
pub mod trace_text;
pub mod trigger;
pub mod worker;

use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    env,
    mq::{MessageQueue, MessageQueueTrait},
};
use embeddings::EmbeddingClient;

pub const TRAJECTORY_EMBEDDINGS_QUEUE: &str = "trace_embeddings_queue";
pub const TRAJECTORY_EMBEDDINGS_EXCHANGE: &str = "trace_embeddings_exchange";
pub const TRAJECTORY_EMBEDDINGS_ROUTING_KEY: &str = "trace_embeddings_routing_key";

/// Traces per queue message; the worker embeds them in one request.
const TRACES_PER_MESSAGE: usize = 16;

/// Read once, like `TRAJECTORY_CONTENT_WRITE_ENABLED`. Writing also needs the
/// embedding client, so the publisher checks both.
pub static EMBEDDINGS_ENABLED: LazyLock<bool> = LazyLock::new(|| {
    env::ai_search::EMBEDDINGS_ENABLED.get()
        && env::optional_string(env::ai_search::EMBEDDINGS_API_KEY).is_some()
});

/// A trace to (re-)embed. The worker reads its messages back from ClickHouse.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TraceEmbeddingMessage {
    pub project_id: Uuid,
    pub trace_id: Uuid,
}

#[derive(Serialize, Deserialize)]
pub struct TraceEmbeddingBatch {
    pub traces: Vec<TraceEmbeddingMessage>,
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

pub async fn publish_traces(
    traces: Vec<TraceEmbeddingMessage>,
    queue: &MessageQueue,
) -> anyhow::Result<()> {
    for chunk in traces.chunks(TRACES_PER_MESSAGE) {
        let payload = serde_json::to_vec(&TraceEmbeddingBatch {
            traces: chunk.to_vec(),
        })?;
        queue
            .publish(
                &payload,
                TRAJECTORY_EMBEDDINGS_EXCHANGE,
                TRAJECTORY_EMBEDDINGS_ROUTING_KEY,
                None,
            )
            .await?;
    }
    Ok(())
}

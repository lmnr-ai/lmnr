//! Consumer of `TRAJECTORY_EMBEDDINGS_QUEUE`: compresses each queued trace's
//! `trajectory_content` messages, embeds them and writes `trace_embeddings`.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use clickhouse::Row;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    AiSearch, TraceEmbeddingBatch, TraceEmbeddingMessage,
    embeddings::EmbeddingError,
    trace_text::{self, Message},
};
use crate::{
    env,
    worker::{HandlerError, MessageHandler},
};

pub const TRACE_EMBEDDINGS_TABLE: &str = "trace_embeddings";

/// Transient failures are requeued at once, so back off before giving the
/// message back: rate limits would otherwise turn into a hot loop.
const TRANSIENT_BACKOFF: Duration = Duration::from_secs(2);

pub struct TraceEmbeddingHandler {
    pub ai_search: Arc<AiSearch>,
}

#[derive(Row, Deserialize)]
struct MessageRow {
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
    session_id: String,
    content: String,
    role: i8,
    is_output: bool,
    start_time: i64,
}

#[derive(Row, Serialize)]
pub struct CHTraceEmbedding {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    pub session_id: String,
    /// The trace's first message, in nanoseconds.
    pub start_time: i64,
    pub model: String,
    pub text: String,
    /// `cl100k_base` tokens of `text`: exact for OpenAI's models.
    pub estimated_tokens: u32,
    pub embedding: Vec<f32>,
}

#[async_trait]
impl MessageHandler for TraceEmbeddingHandler {
    type Message = TraceEmbeddingBatch;

    async fn handle(&self, message: Self::Message) -> Result<(), HandlerError> {
        let mut by_project: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
        for TraceEmbeddingMessage {
            project_id,
            trace_id,
        } in message.traces
        {
            by_project.entry(project_id).or_default().push(trace_id);
        }

        let mut rows = Vec::new();
        for (project_id, trace_ids) in by_project {
            rows.extend(
                self.compress_traces(project_id, &trace_ids)
                    .await
                    .map_err(|e| {
                        log::error!("Failed to read trace messages to embed: {:?}", e);
                        HandlerError::transient(e)
                    })?,
            );
        }
        if rows.is_empty() {
            return Ok(());
        }

        let texts: Vec<String> = rows.iter().map(|r| r.text.clone()).collect();
        let vectors = match self.ai_search.embeddings.embed(&texts).await {
            Ok(vectors) => vectors,
            Err(EmbeddingError::Transient(e)) => {
                log::warn!("Embedding {} traces failed, retrying: {:?}", rows.len(), e);
                tokio::time::sleep(TRANSIENT_BACKOFF).await;
                return Err(HandlerError::transient(e));
            }
            Err(EmbeddingError::Permanent(e)) => {
                log::error!("Embedding {} traces failed: {:?}", rows.len(), e);
                return Err(HandlerError::permanent(e));
            }
        };
        for (row, vector) in rows.iter_mut().zip(vectors) {
            row.embedding = vector;
        }

        insert(&self.ai_search.clickhouse, &rows)
            .await
            .map_err(|e| {
                log::error!("Failed to insert {} trace embeddings: {:?}", rows.len(), e);
                HandlerError::transient(e)
            })
    }
}

impl TraceEmbeddingHandler {
    /// One row per trace with something to embed, its vector still empty.
    async fn compress_traces(
        &self,
        project_id: Uuid,
        trace_ids: &[Uuid],
    ) -> anyhow::Result<Vec<CHTraceEmbedding>> {
        let messages = self
            .ai_search
            .clickhouse
            .query(
                "SELECT trace_id, session_id, content, toInt8(role) AS role, is_output,
                    toUnixTimestamp64Nano(start_time) AS start_time
                FROM trajectory_content FINAL
                WHERE project_id = ? AND trace_id IN ?
                ORDER BY trace_id, start_time, span_id, is_output, position",
            )
            .bind(project_id)
            .bind(trace_ids)
            .fetch_all::<MessageRow>()
            .await?;

        let budget = env::ai_search::EMBEDDINGS_TRACE_TOKEN_BUDGET.get();
        let mut rows = Vec::new();
        for chunk in messages.chunk_by(|a, b| a.trace_id == b.trace_id) {
            let trace: Vec<Message> = chunk
                .iter()
                .map(|m| Message {
                    content: &m.content,
                    role: m.role,
                    is_output: m.is_output,
                })
                .collect();
            let Some(compressed) = trace_text::compress(&trace, budget) else {
                continue;
            };
            rows.push(CHTraceEmbedding {
                project_id,
                trace_id: chunk[0].trace_id,
                session_id: chunk[0].session_id.clone(),
                start_time: chunk[0].start_time,
                model: self.ai_search.embeddings.model.clone(),
                text: compressed.text,
                estimated_tokens: compressed.tokens as u32,
                embedding: Vec::new(),
            });
        }
        Ok(rows)
    }
}

async fn insert(
    clickhouse: &clickhouse::Client,
    rows: &[CHTraceEmbedding],
) -> clickhouse::error::Result<()> {
    let mut insert = clickhouse
        .insert::<CHTraceEmbedding>(TRACE_EMBEDDINGS_TABLE)
        .await?;
    for row in rows {
        insert.write(row).await?;
    }
    insert.end().await
}

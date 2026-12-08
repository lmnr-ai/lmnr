//! Queue a project's traces that have `trajectory_content` messages but no
//! embedding of the configured dimension: traces written before
//! `TRAJECTORY_EMBEDDINGS_ENABLED`, whose trigger never fired, or embedded with
//! another model setting.

use clickhouse::Row;
use serde::Deserialize;
use uuid::Uuid;

use super::{AiSearch, TraceEmbeddingMessage, publish_traces};
use crate::mq::MessageQueue;

/// Traces per `publish_traces` call.
const PUBLISH_CHUNK: usize = 500;

#[derive(Row, Deserialize)]
struct TraceIdRow {
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
}

/// Returns how many traces were queued.
pub async fn backfill_project(
    ai_search: &AiSearch,
    queue: &MessageQueue,
    project_id: Uuid,
) -> anyhow::Result<usize> {
    let mut cursor = ai_search
        .clickhouse
        .query(
            "SELECT DISTINCT trace_id
            FROM trajectory_content
            WHERE project_id = ?
                AND trace_id NOT IN (
                    SELECT trace_id FROM trace_embeddings FINAL
                    WHERE project_id = ? AND length(embedding) = ?
                )",
        )
        .bind(project_id)
        .bind(project_id)
        .bind(ai_search.embeddings.dimensions)
        .fetch::<TraceIdRow>()?;

    let mut queued = 0;
    let mut chunk = Vec::with_capacity(PUBLISH_CHUNK);
    while let Some(row) = cursor.next().await? {
        chunk.push(TraceEmbeddingMessage {
            project_id,
            trace_id: row.trace_id,
        });
        if chunk.len() == PUBLISH_CHUNK {
            queued += chunk.len();
            publish_traces(std::mem::take(&mut chunk), queue).await?;
        }
    }
    queued += chunk.len();
    publish_traces(chunk, queue).await?;
    Ok(queued)
}

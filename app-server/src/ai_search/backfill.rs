//! Queue a project's not-yet-embedded `trajectory_content` steps for embedding:
//! rows written before `TRAJECTORY_EMBEDDINGS_ENABLED`, or embedded with
//! another dimension.

use uuid::Uuid;

use super::{AiSearch, publish_rows};
use crate::{ch::trajectory_content::CHTrajectoryContent, mq::MessageQueue};

/// Rows per `publish_rows` call; it splits further by payload size.
const PUBLISH_CHUNK_ROWS: usize = 500;

/// Returns how many rows were queued. `FINAL` picks each key's winning row, so
/// a key already replaced by its embedded copy is skipped.
pub async fn backfill_project(
    ai_search: &AiSearch,
    queue: &MessageQueue,
    project_id: Uuid,
) -> anyhow::Result<usize> {
    let mut cursor = ai_search
        .clickhouse
        .query(
            "SELECT project_id, session_id, content_hash, content, content_masks, pii_checked,
                toUnixTimestamp64Nano(start_time) AS start_time, trace_id, span_id, position,
                is_output, toInt8(role) AS role
            FROM trajectory_content FINAL
            WHERE project_id = ?
                -- `role` is the Int8 alias here: other, user, assistant, tool.
                AND role IN (0, 2, 3, 4)
                AND length(embedding) != ?",
        )
        .bind(project_id)
        .bind(ai_search.embeddings.dimensions)
        .fetch::<CHTrajectoryContent>()?;

    let mut queued = 0;
    let mut chunk = Vec::with_capacity(PUBLISH_CHUNK_ROWS);
    while let Some(row) = cursor.next().await? {
        chunk.push(row);
        if chunk.len() == PUBLISH_CHUNK_ROWS {
            queued += chunk.len();
            publish_rows(std::mem::take(&mut chunk), queue).await?;
        }
    }
    queued += chunk.len();
    publish_rows(chunk, queue).await?;
    Ok(queued)
}

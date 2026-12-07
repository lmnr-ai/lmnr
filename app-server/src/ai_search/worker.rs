//! Consumer of `TRAJECTORY_EMBEDDINGS_QUEUE`: embeds step rows and writes them
//! back to `trajectory_content` with their vector.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use clickhouse::Row;
use serde::Deserialize;
use uuid::Uuid;

use super::{AiSearch, TrajectoryEmbeddingMessage, embeddings::EmbeddingError, step_text};
use crate::{
    ch::trajectory_content::{CHTrajectoryContentEmbedded, insert_embedded},
    env,
    worker::{HandlerError, MessageHandler},
};

/// Transient failures are requeued at once, so back off before giving the
/// message back: rate limits would otherwise turn into a hot loop.
const TRANSIENT_BACKOFF: Duration = Duration::from_secs(2);

pub struct TrajectoryEmbeddingHandler {
    pub ai_search: Arc<AiSearch>,
}

#[async_trait]
impl MessageHandler for TrajectoryEmbeddingHandler {
    type Message = TrajectoryEmbeddingMessage;

    async fn handle(&self, message: Self::Message) -> Result<(), HandlerError> {
        let max_chars = env::ai_search::EMBEDDINGS_MAX_INPUT_CHARS.get();
        let (rows, texts): (Vec<_>, Vec<_>) = message
            .rows
            .into_iter()
            .filter(|r| step_text::is_step(r.role))
            .filter_map(|r| {
                let text = step_text::render(&r.content, r.role, r.is_output, max_chars)?;
                Some((r, text))
            })
            .unzip();
        if rows.is_empty() {
            return Ok(());
        }

        let vectors = match self.ai_search.embeddings.embed(&texts).await {
            Ok(vectors) => vectors,
            Err(EmbeddingError::Transient(e)) => {
                log::warn!("Embedding {} steps failed, retrying: {:?}", rows.len(), e);
                tokio::time::sleep(TRANSIENT_BACKOFF).await;
                return Err(HandlerError::transient(e));
            }
            Err(EmbeddingError::Permanent(e)) => {
                log::error!("Embedding {} steps failed: {:?}", rows.len(), e);
                return Err(HandlerError::permanent(e));
            }
        };

        let embedded: Vec<CHTrajectoryContentEmbedded> = rows
            .into_iter()
            .zip(vectors)
            .map(|(row, vector)| CHTrajectoryContentEmbedded::new(row, vector))
            .collect();
        // Checked after the embedding call, which can wait out rate limits,
        // so the window left for a delete to slip in is the insert itself.
        let embedded = self.still_unembedded(embedded).await.map_err(|e| {
            log::error!("Failed to look up trajectory rows to embed: {:?}", e);
            HandlerError::transient(e)
        })?;
        if embedded.is_empty() {
            return Ok(());
        }
        insert_embedded(&self.ai_search.clickhouse, &embedded)
            .await
            .map_err(|e| {
                log::error!(
                    "Failed to insert {} embedded trajectory rows: {:?}",
                    embedded.len(),
                    e
                );
                HandlerError::transient(e)
            })
    }
}

#[derive(Row, Deserialize)]
struct StoredKey {
    session_id: String,
    content_hash: [u8; 32],
    start_time: i64,
}

impl TrajectoryEmbeddingHandler {
    /// The rows that are still their key's winning version and have no vector
    /// yet. The embedded copy is a full re-insert, so writing it for a row
    /// deleted or purged since it was queued would bring the content back.
    async fn still_unembedded(
        &self,
        rows: Vec<CHTrajectoryContentEmbedded>,
    ) -> anyhow::Result<Vec<CHTrajectoryContentEmbedded>> {
        let mut by_project: HashMap<Uuid, Vec<CHTrajectoryContentEmbedded>> = HashMap::new();
        for row in rows {
            by_project.entry(row.project_id).or_default().push(row);
        }

        let mut live = Vec::new();
        for (project_id, rows) in by_project {
            let sessions: HashSet<&str> = rows.iter().map(|r| r.session_id.as_str()).collect();
            let hashes: HashSet<String> = rows
                .iter()
                .map(|r| hex::encode_upper(r.content_hash))
                .collect();
            let stored = self
                .ai_search
                .clickhouse
                .query(
                    "SELECT session_id, content_hash,
                        toUnixTimestamp64Nano(start_time) AS start_time
                    FROM trajectory_content FINAL
                    WHERE project_id = ? AND session_id IN ? AND hex(content_hash) IN ?
                        AND length(embedding) != ?",
                )
                .bind(project_id)
                .bind(sessions.into_iter().collect::<Vec<_>>())
                .bind(hashes.into_iter().collect::<Vec<_>>())
                .bind(self.ai_search.embeddings.dimensions)
                .fetch_all::<StoredKey>()
                .await?;
            let stored: HashSet<(String, [u8; 32], i64)> = stored
                .into_iter()
                .map(|k| (k.session_id, k.content_hash, k.start_time))
                .collect();
            live.extend(rows.into_iter().filter(|r| {
                stored.contains(&(r.session_id.clone(), r.content_hash, r.start_time))
            }));
        }
        Ok(live)
    }
}

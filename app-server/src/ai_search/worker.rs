//! Consumer of `TRAJECTORY_EMBEDDINGS_QUEUE`: embeds step rows and writes them
//! back to `trajectory_content` with their vector.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;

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

//! Consumer of `trace_imports_queue`: discovery samples the source, each copy
//! message copies a batch of the sampled traces into ingestion.
//!
//! Both handlers are idempotent, so a message RabbitMQ redelivers after a
//! worker died is simply handled again.

use std::{collections::HashSet, time::Duration};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rand::seq::SliceRandom;
use uuid::Uuid;

use super::{
    ImportMessage,
    db::{self as imports_db, ImportStatus, ItemStatus, PendingItem, SampledTrace, TraceImport},
    publish,
    service::credentials,
    sink::{IngestContext, write_trace},
    source::{SourceError, TraceSource, build_source},
    trace::ImportedTrace,
};
use crate::{
    env::trace_imports::{COPY_BATCH_SIZE, MAX_TRACES},
    features::{Feature, is_feature_enabled},
    utils::limits::get_workspace_bytes_limit_exceeded,
    worker::{HandlerError, MessageHandler},
};

/// Tries of a write no redelivery can repair, 1 s apart and doubling.
const RETRIED_WRITE_ATTEMPTS: u32 = 4;

pub struct TraceImportHandler {
    pub ingest: IngestContext,
    pub clickhouse: clickhouse::Client,
}

#[async_trait]
impl MessageHandler for TraceImportHandler {
    type Message = ImportMessage;

    async fn handle(&self, message: ImportMessage) -> Result<(), HandlerError> {
        match message {
            ImportMessage::Discover {
                project_id,
                import_id,
            } => self.discover(project_id, import_id).await,
            ImportMessage::Copy {
                project_id,
                import_id,
                source_trace_ids,
            } => self.copy(project_id, import_id, &source_trace_ids).await,
        }
    }
}

impl TraceImportHandler {
    async fn load(
        &self,
        project_id: Uuid,
        import_id: Uuid,
    ) -> Result<Option<TraceImport>, HandlerError> {
        imports_db::get_import(&self.ingest.db.pool, project_id, import_id)
            .await
            .map_err(HandlerError::transient)
    }

    async fn fail(&self, import: &TraceImport, error: &str) -> Result<(), HandlerError> {
        log::warn!("Trace import {} failed: {error}", import.id);
        imports_db::end_import(
            &self.ingest.db.pool,
            import.project_id,
            import.id,
            ImportStatus::Failed,
            error,
        )
        .await
        .map_err(HandlerError::transient)?;
        Ok(())
    }

    async fn discover(&self, project_id: Uuid, import_id: Uuid) -> Result<(), HandlerError> {
        let Some(import) = self.load(project_id, import_id).await? else {
            return Ok(());
        };
        let to_copy = match import.status {
            ImportStatus::Discovering => {
                let source = match open_source(&import) {
                    Ok(source) => source,
                    Err(e) => return self.fail(&import, &e).await,
                };
                let sample = match sample_traces(source.as_ref(), &import).await {
                    Ok(sample) => sample,
                    Err(e) => return self.fail(&import, &e).await,
                };
                let Some(inserted) =
                    imports_db::record_sample(&self.ingest.db.pool, project_id, import_id, &sample)
                        .await
                        .map_err(HandlerError::transient)?
                else {
                    return Ok(());
                };
                log::info!(
                    "Trace import {import_id}: sampled {}, copying {}",
                    sample.len(),
                    inserted.len()
                );
                inserted
            }
            // Redelivered after the sample was recorded, so some copy
            // messages may never have gone out. Repeats are skipped per trace.
            ImportStatus::Copying => {
                imports_db::pending_source_ids(&self.ingest.db.pool, import_id)
                    .await
                    .map_err(HandlerError::transient)?
            }
            _ => return Ok(()),
        };

        for batch in to_copy.chunks(COPY_BATCH_SIZE.get().max(1)) {
            let message = ImportMessage::Copy {
                project_id,
                import_id,
                source_trace_ids: batch.to_vec(),
            };
            publish(&self.ingest.queue, &message)
                .await
                .map_err(HandlerError::transient)?;
        }
        Ok(())
    }

    async fn copy(
        &self,
        project_id: Uuid,
        import_id: Uuid,
        source_trace_ids: &[String],
    ) -> Result<(), HandlerError> {
        let Some(import) = self.load(project_id, import_id).await? else {
            return Ok(());
        };
        if import.status != ImportStatus::Copying {
            return Ok(());
        }
        if is_feature_enabled(Feature::UsageLimit) {
            let exceeded = get_workspace_bytes_limit_exceeded(
                self.ingest.db.clone(),
                self.clickhouse.clone(),
                self.ingest.cache.clone(),
                self.ingest.queue.clone(),
                project_id,
            )
            .await;
            if exceeded.is_ok_and(|exceeded| exceeded) {
                return self.fail(&import, "Workspace data limit exceeded").await;
            }
        }
        let source = match open_source(&import) {
            Ok(source) => source,
            Err(e) => return self.fail(&import, &e).await,
        };

        let pending = imports_db::pending_items(&self.ingest.db.pool, import_id, source_trace_ids)
            .await
            .map_err(HandlerError::transient)?;
        if !pending.is_empty() {
            let ids: Vec<String> = pending
                .iter()
                .map(|item| item.source_trace_id.clone())
                .collect();
            let fetched = source.fetch_traces(&ids, import.start_time).await;
            for (item, trace) in pending.into_iter().zip(fetched) {
                self.store_trace(&import, item, trace).await?;
            }
        }
        imports_db::complete_finished_imports(&self.ingest.db.pool, Some(import_id))
            .await
            .map_err(HandlerError::transient)?;
        Ok(())
    }

    /// Claims the trace and publishes it, or records why it couldn't be.
    async fn store_trace(
        &self,
        import: &TraceImport,
        item: PendingItem,
        trace: Result<ImportedTrace, SourceError>,
    ) -> Result<(), HandlerError> {
        let pool = &self.ingest.db.pool;
        let (trace, start_time) = match checked(trace, item.trace_id) {
            Ok(checked) => checked,
            Err(error) => {
                return self
                    .fail_trace(import, &item, ItemStatus::Pending, &error)
                    .await;
            }
        };
        let claimed = imports_db::claim_item(pool, import.id, &item.source_trace_id, start_time)
            .await
            .map_err(HandlerError::transient)?;
        if !claimed {
            return Ok(());
        }
        match write_trace(&self.ingest, import.project_id, import.id, &trace).await {
            // Retried here: a redelivered `Copy` only reads `pending` items,
            // so it can't record a trace that is already stored.
            Ok(written) => retried(|| {
                imports_db::mark_item_copied(
                    pool,
                    import.id,
                    &item.source_trace_id,
                    written.span_count as i32,
                    written.start_time,
                )
            })
            .await
            .map_err(HandlerError::transient),
            Err(e) => {
                let error = format!("Storing the trace failed: {e}");
                self.fail_trace(import, &item, ItemStatus::Copying, &error)
                    .await
            }
        }
    }

    async fn fail_trace(
        &self,
        import: &TraceImport,
        item: &PendingItem,
        from: ItemStatus,
        error: &str,
    ) -> Result<(), HandlerError> {
        log::warn!(
            "Trace import {}: failed to copy trace {}: {error}",
            import.id,
            item.source_trace_id
        );
        imports_db::fail_item(
            &self.ingest.db.pool,
            import.id,
            &item.source_trace_id,
            from,
            error,
        )
        .await
        .map_err(HandlerError::transient)
    }
}

/// For a write that records what already happened to a trace, so losing it
/// would leave the record wrong.
pub async fn retried<F, Fut>(mut write: F) -> anyhow::Result<()>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let mut delay = Duration::from_secs(1);
    for _ in 1..RETRIED_WRITE_ATTEMPTS {
        match write().await {
            Ok(()) => return Ok(()),
            Err(e) => log::warn!("Trace import write failed, retrying in {delay:?}: {e:?}"),
        }
        tokio::time::sleep(delay).await;
        delay *= 2;
    }
    write().await
}

/// The fetched trace with its start, or the message stored on the failed
/// trace.
fn checked(
    trace: Result<ImportedTrace, SourceError>,
    trace_id: Uuid,
) -> Result<(ImportedTrace, DateTime<Utc>), String> {
    let trace = trace.map_err(|e| format!("Reading the trace failed: {e}"))?;
    if trace.trace_id != trace_id {
        return Err("The source returned a different trace".to_string());
    }
    let start_time = trace.start_time().ok_or("Trace has no spans")?;
    Ok((trace, start_time))
}

fn open_source(import: &TraceImport) -> Result<Box<dyn TraceSource>, String> {
    let credentials = credentials(import).map_err(|e| e.to_string())?;
    build_source(&import.source, &credentials, &import.config).map_err(|e| e.to_string())
}

/// `max_traces` root traces picked at random from those since the import's
/// start time. Errors are the import's failure message.
async fn sample_traces(
    source: &dyn TraceSource,
    import: &TraceImport,
) -> Result<Vec<SampledTrace>, String> {
    let max_traces = import.max_traces.max(0) as usize;
    let scan_limit = MAX_TRACES.get().max(max_traces);
    let mut listed: Vec<String> = Vec::new();
    let mut cursor = None;
    loop {
        let page = source
            .list_traces(import.start_time, cursor)
            .await
            .map_err(|e| format!("Listing traces failed: {e}"))?;
        listed.extend(page.trace_ids);
        cursor = page.next_cursor;
        if cursor.is_none() || listed.len() >= scan_limit {
            break;
        }
    }
    // A source may list a trace on two pages (Langfuse lists root
    // observations, and a trace can have several).
    let mut seen = HashSet::new();
    listed.retain(|id| seen.insert(id.clone()));
    listed.shuffle(&mut rand::rng());
    listed.truncate(max_traces);
    listed
        .into_iter()
        .map(|source_trace_id| {
            let trace_id = source
                .trace_id(&source_trace_id)
                .map_err(|e| format!("Unexpected trace id {source_trace_id}: {e}"))?;
            Ok(SampledTrace {
                source_trace_id,
                trace_id,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    async fn calls_until(succeeds_on: u32) -> (anyhow::Result<()>, u32) {
        let calls = AtomicU32::new(0);
        let result = retried(|| async {
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call >= succeeds_on {
                Ok(())
            } else {
                Err(anyhow::anyhow!("connection reset"))
            }
        })
        .await;
        (result, calls.load(Ordering::SeqCst))
    }

    #[tokio::test(start_paused = true)]
    async fn a_retried_write_stops_at_the_first_success() {
        let (result, calls) = calls_until(3).await;
        assert!(result.is_ok());
        assert_eq!(calls, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_retried_write_gives_up_after_its_attempts() {
        let (result, calls) = calls_until(u32::MAX).await;
        assert!(result.is_err());
        assert_eq!(calls, RETRIED_WRITE_ATTEMPTS);
    }
}

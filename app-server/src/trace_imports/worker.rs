//! Consumer of `trace_imports_queue`: discovery samples the source, each copy
//! message copies a batch of the sampled traces into ingestion.

use std::{collections::HashSet, convert::Infallible, time::Duration};

use async_trait::async_trait;
use rand::seq::SliceRandom;
use sqlx::PgPool;
use tokio::time::{Instant, MissedTickBehavior};
use uuid::Uuid;

use super::{
    ImportMessage,
    db::{self as imports_db, ImportStatus, SampledTrace, TraceImport},
    publish,
    service::credentials,
    sink::{IngestContext, write_trace},
    source::{TraceSource, build_source},
    trace::ImportedTrace,
};
use crate::{
    env::trace_imports::{COPY_BATCH_SIZE, MAX_TRACES, STUCK_TIMEOUT_SECS},
    features::{Feature, is_feature_enabled},
    utils::limits::get_workspace_bytes_limit_exceeded,
    worker::{HandlerError, MessageHandler},
};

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
        if import.status != ImportStatus::Discovering {
            return Ok(());
        }
        let source = match open_source(&import) {
            Ok(source) => source,
            Err(e) => return self.fail(&import, &e).await,
        };
        let sample = match sample_traces(&self.ingest.db.pool, source.as_ref(), &import).await {
            Ok(sample) => sample,
            Err(e) => return self.fail(&import, &e).await,
        };

        let Some(to_copy) =
            imports_db::record_sample(&self.ingest.db.pool, project_id, import_id, &sample)
                .await
                .map_err(HandlerError::transient)?
        else {
            return Ok(());
        };
        log::info!(
            "Trace import {import_id}: sampled {}, copying {}",
            sample.len(),
            to_copy.len()
        );
        // Published off the handler: a consumer that publishes to its own
        // full queue waits for itself. Batches lost here are pending items
        // the sweep re-publishes.
        let queue = self.ingest.queue.clone();
        tokio::spawn(async move {
            for batch in to_copy.chunks(COPY_BATCH_SIZE.get().max(1)) {
                let message = ImportMessage::Copy {
                    project_id,
                    import_id,
                    source_trace_ids: batch.to_vec(),
                };
                if let Err(e) = publish(&queue, &message).await {
                    log::error!(
                        "Trace import {import_id}: failed to publish copy batches, \
                         leaving them to the sweep: {e:?}"
                    );
                    return;
                }
            }
        });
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

        let mut claimed: Vec<(String, Uuid)> = Vec::with_capacity(source_trace_ids.len());
        for source_trace_id in source_trace_ids {
            if let Some(trace_id) =
                imports_db::claim_item(&self.ingest.db.pool, import_id, source_trace_id)
                    .await
                    .map_err(HandlerError::transient)?
            {
                claimed.push((source_trace_id.clone(), trace_id));
            }
        }
        if claimed.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = claimed.iter().map(|(id, _)| id.clone()).collect();
        let fetched = tokio::select! {
            fetched = source.fetch_traces(&ids, import.start_time) => fetched,
            never = keep_claimed(&self.ingest.db.pool, import_id, &ids) => match never {},
        };

        log::debug!(
            "Trace import {import_id} [copy]: fetched {} of {} claimed traces",
            fetched.iter().filter(|trace| trace.is_ok()).count(),
            ids.len()
        );
        for ((source_trace_id, trace_id), trace) in claimed.into_iter().zip(fetched) {
            let copied = match trace {
                Ok(trace) => {
                    log::debug!(
                        "Trace import {import_id} [copy]: trace {source_trace_id} -> {trace_id}: {} spans",
                        trace.spans.len()
                    );
                    self.store_trace(&import, &source_trace_id, trace_id, trace)
                        .await
                }
                Err(e) => Err(format!("Reading the trace failed: {e}")),
            };
            if let Err(error) = copied {
                log::warn!(
                    "Trace import {import_id}: failed to copy trace {source_trace_id}: {error}"
                );
                imports_db::fail_items(
                    &self.ingest.db.pool,
                    import_id,
                    std::slice::from_ref(&source_trace_id),
                    &error,
                )
                .await
                .map_err(HandlerError::transient)?;
            }
        }
        Ok(())
    }

    /// Errors are the message stored on the failed trace.
    async fn store_trace(
        &self,
        import: &TraceImport,
        source_trace_id: &str,
        trace_id: Uuid,
        trace: ImportedTrace,
    ) -> Result<(), String> {
        if trace.trace_id != trace_id {
            return Err("The source returned a different trace".to_string());
        }
        let start_time = trace.start_time().ok_or("Trace has no spans")?;
        let marked = imports_db::mark_item_publishing(
            &self.ingest.db.pool,
            import.id,
            source_trace_id,
            start_time,
        )
        .await
        .map_err(|e| format!("Recording the copy failed: {e}"))?;
        if !marked {
            log::warn!(
                "Trace import {}: trace {source_trace_id} timed out before publishing; not stored",
                import.id
            );
            return Ok(());
        }
        let written = write_trace(&self.ingest, import.project_id, import.id, &trace)
            .await
            .map_err(|e| format!("Storing the trace failed: {e}"))?;
        imports_db::mark_item_copied(
            &self.ingest.db.pool,
            import.id,
            source_trace_id,
            written.span_count as i32,
            written.start_time,
        )
        .await
        .map_err(|e| format!("Recording the copy failed: {e}"))
    }
}

/// Touches the claimed items until dropped. A batch fetch may wait out a
/// source's rate limits for longer than the stuck timeout; a crashed worker
/// stops touching, so the sweep still fails its items.
async fn keep_claimed(pool: &PgPool, import_id: Uuid, source_trace_ids: &[String]) -> Infallible {
    let period = Duration::from_secs((STUCK_TIMEOUT_SECS.get() / 3).max(1));
    let mut ticks = tokio::time::interval_at(Instant::now() + period, period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        ticks.tick().await;
        if let Err(e) = imports_db::touch_items(pool, import_id, source_trace_ids).await {
            log::warn!("Trace import {import_id}: failed to record copy progress: {e:?}");
        }
    }
}

fn open_source(import: &TraceImport) -> Result<Box<dyn TraceSource>, String> {
    let credentials = credentials(import).map_err(|e| e.to_string())?;
    build_source(&import.source, &credentials, &import.config).map_err(|e| e.to_string())
}

/// `max_traces` root traces picked at random from those since the import's
/// start time. Errors are the import's failure message. Each page touches the
/// import, so the sweep can tell a long discovery from a lost one.
async fn sample_traces(
    pool: &PgPool,
    source: &dyn TraceSource,
    import: &TraceImport,
) -> Result<Vec<SampledTrace>, String> {
    let max_traces = import.max_traces.max(0) as usize;
    let scan_limit = MAX_TRACES.get().max(max_traces);
    let mut listed: Vec<String> = Vec::new();
    let mut cursor = None;
    log::debug!(
        "Trace import {} [discover]: source {}, start_time {}, max_traces {max_traces}, scan_limit {scan_limit}",
        import.id,
        import.source,
        import.start_time
    );
    let mut page_number = 0;
    loop {
        let page = source
            .list_traces(import.start_time, cursor)
            .await
            .map_err(|e| {
                log::debug!(
                    "Trace import {} [discover]: listing failed: {e:?}",
                    import.id
                );
                format!("Listing traces failed: {e}")
            })?;
        log::debug!(
            "Trace import {} [discover]: page {page_number}: {} trace ids (first: {:?}), next cursor: {}",
            import.id,
            page.trace_ids.len(),
            page.trace_ids.iter().take(3).collect::<Vec<_>>(),
            page.next_cursor.is_some()
        );
        page_number += 1;
        listed.extend(page.trace_ids);
        if let Err(e) = imports_db::touch_import(pool, import.id).await {
            log::warn!(
                "Trace import {}: failed to record progress: {e:?}",
                import.id
            );
        }
        cursor = page.next_cursor;
        if cursor.is_none() || listed.len() >= scan_limit {
            break;
        }
    }
    // A source may list a trace on two pages (Langfuse lists root
    // observations, and a trace can have several).
    let mut seen = HashSet::new();
    let listed_with_duplicates = listed.len();
    listed.retain(|id| seen.insert(id.clone()));
    log::debug!(
        "Trace import {} [discover]: listed {listed_with_duplicates} ids, {} distinct",
        import.id,
        listed.len()
    );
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

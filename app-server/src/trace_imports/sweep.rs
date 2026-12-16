//! Keeps imports moving: fails copies that stalled, re-publishes messages
//! that were lost, and completes imports with nothing left to copy.
//!
//! Runs on every consumer replica. Each step is a claim in Postgres, so
//! overlapping passes on several replicas don't repeat each other's work.

use std::{collections::HashMap, sync::Arc, time::Duration};

use anyhow::Result;
use chrono::{DateTime, Utc};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{ImportMessage, db as imports_db, publish};
use crate::{
    db::DB,
    env::trace_imports::{COPY_BATCH_SIZE, STUCK_TIMEOUT_SECS, SWEEP_INTERVAL_SECS},
    mq::MessageQueue,
};

/// Stalled traces re-published per pass; the rest wait for the next one.
const PASS_LIMIT: i64 = 2_000;

#[derive(PartialEq, Eq, Hash)]
struct ImportKey {
    project_id: Uuid,
    import_id: Uuid,
}

#[derive(Clone)]
pub struct SweepContext {
    pub db: Arc<DB>,
    pub queue: Arc<MessageQueue>,
}

pub async fn run_sweep(ctx: SweepContext, shutdown: CancellationToken) {
    let period = Duration::from_secs(SWEEP_INTERVAL_SECS.get().max(1));
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            _ = interval.tick() => {}
        }
        if let Err(e) = sweep(&ctx).await {
            log::error!("Trace import sweep failed: {e:?}");
        }
    }
}

async fn sweep(ctx: &SweepContext) -> Result<()> {
    let stuck_before = Utc::now() - chrono::Duration::seconds(STUCK_TIMEOUT_SECS.get() as i64);
    let failed = imports_db::fail_stuck_items(&ctx.db.pool, stuck_before).await?;
    if failed > 0 {
        log::warn!("Trace imports: {failed} trace(s) did not finish copying in time");
    }
    republish_stalled(ctx, stuck_before).await?;
    imports_db::complete_finished_imports(&ctx.db.pool).await?;
    Ok(())
}

/// Re-publishes the messages of imports that stopped moving: a `Discover`
/// lost before or during discovery, and `Copy` batches lost after the sample
/// was recorded. Both handlers are idempotent, so a message that was only
/// slow is merely repeated.
async fn republish_stalled(ctx: &SweepContext, before: DateTime<Utc>) -> Result<()> {
    for import in imports_db::claim_stalled_discoveries(&ctx.db.pool, before).await? {
        log::warn!("Trace import {}: re-publishing discovery", import.id);
        let message = ImportMessage::Discover {
            project_id: import.project_id,
            import_id: import.id,
        };
        publish(&ctx.queue, &message).await?;
    }

    let mut by_import: HashMap<ImportKey, Vec<String>> = HashMap::new();
    for item in imports_db::claim_stalled_pending(&ctx.db.pool, before, PASS_LIMIT).await? {
        by_import
            .entry(ImportKey {
                project_id: item.project_id,
                import_id: item.import_id,
            })
            .or_default()
            .push(item.source_trace_id);
    }
    for (
        ImportKey {
            project_id,
            import_id,
        },
        source_trace_ids,
    ) in by_import
    {
        log::warn!(
            "Trace import {import_id}: re-publishing {} pending trace(s)",
            source_trace_ids.len()
        );
        for batch in source_trace_ids.chunks(COPY_BATCH_SIZE.get().max(1)) {
            let message = ImportMessage::Copy {
                project_id,
                import_id,
                source_trace_ids: batch.to_vec(),
            };
            publish(&ctx.queue, &message).await?;
        }
    }
    Ok(())
}

//! Fails traces whose worker died mid-publish, and completes the imports they
//! held open. Lost messages need no sweep: RabbitMQ redelivers a message
//! whose worker died, and both handlers are idempotent.
//!
//! Runs on every consumer replica; both steps are single UPDATEs, so
//! overlapping passes don't repeat each other's work.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use chrono::Utc;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::db as imports_db;
use crate::{
    db::DB,
    env::trace_imports::{STUCK_TIMEOUT_SECS, SWEEP_INTERVAL_SECS},
};

pub async fn run_sweep(db: Arc<DB>, shutdown: CancellationToken) {
    let period = Duration::from_secs(SWEEP_INTERVAL_SECS.get().max(1));
    let mut interval = tokio::time::interval(period);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            _ = interval.tick() => {}
        }
        if let Err(e) = sweep(&db).await {
            log::error!("Trace import sweep failed: {e:?}");
        }
    }
}

async fn sweep(db: &DB) -> Result<()> {
    let stuck_before = Utc::now() - chrono::Duration::seconds(STUCK_TIMEOUT_SECS.get() as i64);
    let failed = imports_db::fail_stuck_items(&db.pool, stuck_before).await?;
    if failed > 0 {
        log::warn!("Trace imports: {failed} trace(s) did not finish copying in time");
    }
    imports_db::complete_finished_imports(&db.pool, None).await?;
    Ok(())
}

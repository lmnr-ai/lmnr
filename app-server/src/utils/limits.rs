use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, Months, Utc};
use uuid::Uuid;

#[cfg(feature = "signals")]
use crate::{
    cache::keys::WORKSPACE_SIGNAL_COST_CACHE_KEY,
    ch::limits::{WorkspaceSignalTokens, get_workspace_signal_tokens_by_project_ids},
    env::usage_limits,
};

use crate::{
    cache::{
        Cache, CacheTrait,
        keys::{
            HARD_LIMIT_NOTIFIED_CACHE_KEY, PROJECT_CACHE_KEY, WORKSPACE_BYTES_USAGE_CACHE_KEY,
            WORKSPACE_USAGE_WARNINGS_CACHE_KEY,
        },
    },
    ch::limits::{complete_months_elapsed, get_workspace_bytes_ingested_by_project_ids},
    db::{
        self, DB,
        projects::{ProjectWithWorkspaceBillingInfo, WorkspaceTierName},
        usage_warnings::{self, UsageItem},
    },
    mq::MessageQueue,
    notifications::{self, NotificationDefinitionType, NotificationKind, NotificationMessage},
};
// For workspaces over the limit, expire the cache after 24 hours,
// so that it resets in the next billing period (+/- 1 day).
const WORKSPACE_USAGE_TTL_SECONDS: u64 = 60 * 60 * 24; // 24 hours
/// TTL for the fail-open 0 seeded when ClickHouse can't report usage: spares it a query
/// per batch during an outage, and the real total is read again soon after it recovers.
const WORKSPACE_USAGE_QUERY_FAILED_TTL_SECONDS: u64 = 60;

/// TTL for cached usage warnings per workspace. The cache is explicitly cleared
/// by the frontend whenever warnings are added or removed, so a long TTL is fine.
const USAGE_WARNINGS_CACHE_TTL_SECONDS: u64 = 60 * 60 * 24 * 7; // 7 days

/// TTL for cached project + workspace billing info. The frontend explicitly
/// removes this key whenever the underlying data changes (tier switch, custom
/// limit edit, project create/delete), so the TTL is just a backstop against an
/// entry that was never invalidated.
const PROJECT_CACHE_TTL_SECONDS: u64 = 60 * 60 * 24 * 7; // 7 days

/// TTL for the cached hard-limit `last_notified_at` per `(workspace, usage_item)`.
/// The frontend evicts this key whenever it deletes the underlying DB dedup row
/// (limit removal/raise), so the short TTL is just a backstop bounding how long
/// a failed eviction can keep suppressing the Postgres re-check.
const HARD_LIMIT_NOTIFIED_CACHE_TTL_SECONDS: u64 = 60 * 5; // 5 minutes

/// Only Free stops at the data allowance. Trials ingest past it like paid Pro (an
/// acquisition choice) yet are never billed: they carry no metered prices, and
/// conversion restarts the usage window at the trial end.
fn is_capped_at_allowance(project_info: &ProjectWithWorkspaceBillingInfo) -> bool {
    project_info.tier_name.is_free()
}

/// Returns the effective bytes hard limit for a workspace, or None if no limit should be enforced.
///
/// - For free tier: always uses the tier limit (custom limits are not allowed).
/// - For paid tiers and trials: uses custom limit when set, else no limit is enforced.
fn get_effective_bytes_limit(project_info: &ProjectWithWorkspaceBillingInfo) -> Option<i64> {
    if is_capped_at_allowance(project_info) {
        return Some(project_info.bytes_limit);
    }
    project_info.custom_bytes_limit
}

/// Compute the start of the current billing period from workspace reset_time.
fn current_billing_period_start(reset_time: DateTime<Utc>) -> DateTime<Utc> {
    let now = Utc::now();
    let months_elapsed = complete_months_elapsed(reset_time, now);
    if months_elapsed > 0 {
        reset_time
            .checked_add_months(Months::new(months_elapsed))
            .unwrap_or(reset_time)
    } else {
        reset_time
    }
}

/// Recompute bytes usage from ClickHouse and seed the cache, returning the cached total
/// if another seed got there first. A failed query fails open with 0, cached only briefly:
/// batches count up from it, so it would otherwise hold off the hard limit.
async fn seed_workspace_bytes_usage(
    clickhouse: clickhouse::Client,
    cache: &Cache,
    cache_key: &str,
    workspace_project_ids: Vec<Uuid>,
    reset_time: DateTime<Utc>,
    project_id: Uuid,
) -> i64 {
    let (bytes, ttl_seconds) = match get_workspace_bytes_ingested_by_project_ids(
        clickhouse,
        workspace_project_ids,
        reset_time,
    )
    .await
    {
        Ok(bytes) => (bytes as i64, WORKSPACE_USAGE_TTL_SECONDS),
        Err(e) => {
            log::error!(
                "Failed to get workspace bytes ingested for project [{}]: {:?}",
                project_id,
                e
            );
            (0, WORKSPACE_USAGE_QUERY_FAILED_TTL_SECONDS)
        }
    };

    // NX: a concurrent seed (or a key a failed `get` hid) may already be taking increments,
    // and overwriting it with this snapshot or a fail-open 0 would drop them.
    match cache
        .insert_with_ttl_if_absent::<i64>(cache_key, bytes, ttl_seconds)
        .await
    {
        Ok(true) => bytes,
        Ok(false) => cache
            .get::<i64>(cache_key)
            .await
            .ok()
            .flatten()
            .unwrap_or(bytes),
        Err(e) => {
            log::error!(
                "Failed to insert workspace bytes ingested cache for project [{}]: {:?}",
                project_id,
                e
            );
            bytes
        }
    }
}

pub async fn get_workspace_bytes_limit_exceeded(
    db: Arc<DB>,
    clickhouse: clickhouse::Client,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    project_id: Uuid,
) -> Result<bool> {
    let project_info =
        match get_workspace_info_for_project_id(db.clone(), cache.clone(), project_id).await? {
            Some(info) => info,
            None => {
                log::warn!(
                    "Project [{}] or its workspace no longer exists, skipping bytes limit check",
                    project_id,
                );
                return Ok(false);
            }
        };

    let effective_limit = match get_effective_bytes_limit(&project_info) {
        Some(limit) => limit,
        None => return Ok(false),
    };

    let workspace_id = project_info.workspace_id;
    let cache_key = format!("{WORKSPACE_BYTES_USAGE_CACHE_KEY}:{workspace_id}");

    let bytes_ingested = match cache.get::<i64>(&cache_key).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) | Err(_) => {
            seed_workspace_bytes_usage(
                clickhouse,
                &cache,
                &cache_key,
                project_info.workspace_project_ids,
                project_info.reset_time,
                project_id,
            )
            .await
        }
    };

    // Enforcement also notifies: if a workspace is already over the cap (e.g. a
    // custom limit was lowered below current usage), no further ingestion batch
    // reaches the update path, so this gate is the only place the owner email
    // can fire. check_notify_hard_limit dedups per billing cycle via the DB
    // last_notified_at, so calling it here as well as from the update path is safe.
    check_notify_hard_limit(
        db,
        cache,
        queue,
        workspace_id,
        project_info.reset_time,
        UsageItem::Bytes,
        bytes_ingested,
        Some(effective_limit),
    )
    .await;

    Ok(bytes_ingested >= effective_limit)
}

#[cfg(feature = "signals")]
pub async fn get_workspace_signal_runs_limit_exceeded(
    db: Arc<DB>,
    clickhouse: clickhouse::Client,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    project_id: Uuid,
) -> Result<bool> {
    let project_info = match get_workspace_info_for_project_id(
        db.clone(),
        cache.clone(),
        project_id,
    )
    .await?
    {
        Some(info) => info,
        None => {
            log::warn!(
                "Project [{}] or its workspace no longer exists, skipping signal runs limit check",
                project_id,
            );
            return Ok(false);
        }
    };

    // Free has no Signals at all; existing signals stay but never run.
    if project_info.tier_name.is_free() {
        return Ok(true);
    }

    // Paid tiers and trials run Signals until a user-configured hard limit.
    let Some(effective_limit) = project_info.signal_cost_hard_limit_micro_usd else {
        return Ok(false);
    };

    let workspace_id = project_info.workspace_id;
    let signal_cost = get_workspace_signal_cost(clickhouse, &cache, &project_info).await?;
    log::debug!(
        "Workspace signal cost check: {}/{} micro-USD",
        signal_cost,
        effective_limit
    );

    // See get_workspace_bytes_limit_exceeded: enforcement is the only path that
    // notifies when usage is already over a user-configured cap. Dedup via the
    // DB last_notified_at.
    check_notify_hard_limit(
        db,
        cache,
        queue,
        workspace_id,
        project_info.reset_time,
        UsageItem::SignalCost,
        signal_cost,
        Some(effective_limit),
    )
    .await;

    Ok(signal_cost >= effective_limit)
}

pub async fn update_workspace_bytes_ingested(
    db: Arc<DB>,
    clickhouse: clickhouse::Client,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    project_id: Uuid,
    bytes: usize,
) -> Result<()> {
    let project_info =
        match get_workspace_info_for_project_id(db.clone(), cache.clone(), project_id).await {
            Ok(Some(info)) => info,
            Ok(None) => {
                log::warn!(
                    "Project [{}] or its workspace no longer exists, skipping bytes usage update",
                    project_id,
                );
                return Ok(());
            }
            Err(e) => {
                log::error!(
                    "Failed to get workspace info for project [{}]: {:?}",
                    project_id,
                    e
                );
                return Err(anyhow::anyhow!(
                    "Failed to get workspace info for project [{}]: {:?}",
                    project_id,
                    e
                ));
            }
        };

    let workspace_id = project_info.workspace_id;
    // Capture before `workspace_project_ids` is moved into the ClickHouse query below.
    let effective_bytes_limit = get_effective_bytes_limit(&project_info);

    let cache_key = format!("{WORKSPACE_BYTES_USAGE_CACHE_KEY}:{workspace_id}");

    let current_value = match cache.get::<i64>(&cache_key).await {
        Ok(Some(_)) => {
            // Cache exists - atomically increment it
            match cache.increment(&cache_key, bytes as i64).await {
                Ok(new_val) => {
                    // INCRBY recreates a key that expired after get() with no TTL; a result equal
                    // to this batch means it was missing or 0, so expire it soon to re-read it.
                    if bytes > 0
                        && new_val == bytes as i64
                        && let Err(e) = cache
                            .set_ttl(&cache_key, WORKSPACE_USAGE_QUERY_FAILED_TTL_SECONDS)
                            .await
                    {
                        log::error!(
                            "Failed to set workspace bytes ingested cache TTL for project [{}]: {:?}",
                            project_id,
                            e
                        );
                    }
                    new_val
                }
                Err(e) => {
                    log::error!(
                        "Failed to increment workspace bytes ingested cache for project [{}]: {:?}",
                        project_id,
                        e
                    );
                    return Ok(());
                }
            }
        }
        Ok(None) | Err(_) => {
            // We do not add the current value, because Clickhouse likely has already ingested
            // the current payload. Even if it didn't, it's safer to underestimate, so that:
            // - for soft limits, the limit is less likely to be silently skipped
            // - for hard limits, the limit is not hit prematurely
            seed_workspace_bytes_usage(
                clickhouse,
                &cache,
                &cache_key,
                project_info.workspace_project_ids,
                project_info.reset_time,
                project_id,
            )
            .await
        }
    };

    check_soft_limits(
        db.clone(),
        cache.clone(),
        queue.clone(),
        workspace_id,
        project_info.reset_time,
        UsageItem::Bytes,
        current_value,
        &project_info.tier_name,
        project_info.trialing,
    )
    .await;

    check_notify_hard_limit(
        db,
        cache,
        queue,
        workspace_id,
        project_info.reset_time,
        UsageItem::Bytes,
        current_value,
        effective_bytes_limit,
    )
    .await;

    Ok(())
}

#[cfg(feature = "signals")]
fn signal_cost_cache_key(workspace_id: Uuid, billing_start: DateTime<Utc>) -> String {
    format!(
        "{WORKSPACE_SIGNAL_COST_CACHE_KEY}:{workspace_id}:{}",
        billing_start.timestamp()
    )
}

/// Billable Signals cost of the workspace this billing period, in micro-USD.
/// Served from the `workspace_signal_cost` counter; a miss seeds it from
/// ClickHouse for `WORKSPACE_SIGNAL_COST_TTL_SECONDS`.
#[cfg(feature = "signals")]
async fn get_workspace_signal_cost(
    clickhouse: clickhouse::Client,
    cache: &Cache,
    project_info: &ProjectWithWorkspaceBillingInfo,
) -> Result<i64> {
    let billing_start = current_billing_period_start(project_info.reset_time);
    let cache_key = signal_cost_cache_key(project_info.workspace_id, billing_start);

    if let Ok(Some(cost)) = cache.get::<i64>(&cache_key).await {
        return Ok(cost);
    }

    let WorkspaceSignalTokens {
        input_tokens,
        cache_read_tokens,
        output_tokens,
    } = get_workspace_signal_tokens_by_project_ids(
        clickhouse,
        project_info.workspace_project_ids.clone(),
        billing_start,
    )
    .await?;
    // Priced at current rates, so a rate change re-prices history on the next seed.
    let cost =
        crate::utils::signal_token_cost_micro_usd(input_tokens, cache_read_tokens, output_tokens)
            as i64;

    // NX: a concurrent seed (or a key a failed `get` hid) may already be taking
    // increments, and overwriting it with this older snapshot would drop them
    // for a whole fresh TTL. Defer to the live value instead.
    match cache
        .insert_with_ttl_if_absent::<i64>(
            &cache_key,
            cost,
            usage_limits::WORKSPACE_SIGNAL_COST_TTL_SECONDS.get(),
        )
        .await
    {
        Ok(true) => Ok(cost),
        Ok(false) => Ok(cache
            .get::<i64>(&cache_key)
            .await
            .ok()
            .flatten()
            .unwrap_or(cost)),
        Err(e) => {
            log::error!(
                "Failed to cache signal cost for workspace [{}]: {:?}",
                project_info.workspace_id,
                e
            );
            Ok(cost)
        }
    }
}

/// Add a write's billable Signals cost to the workspace counter, then fire any
/// soft-limit warnings and the hard-limit email the new total crosses.
/// `cost_micro_usd` is 0 for writes covered by the one-time credit.
#[cfg(feature = "signals")]
pub async fn record_workspace_signal_cost(
    db: Arc<DB>,
    clickhouse: clickhouse::Client,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    project_id: Uuid,
    cost_micro_usd: i64,
) -> Result<()> {
    let project_info = match get_workspace_info_for_project_id(
        db.clone(),
        cache.clone(),
        project_id,
    )
    .await
    {
        Ok(Some(info)) => info,
        Ok(None) => {
            log::warn!(
                "Project [{}] or its workspace no longer exists, skipping signal runs usage update",
                project_id,
            );
            return Ok(());
        }
        Err(e) => {
            log::error!(
                "Failed to get workspace info for project [{}]: {:?}",
                project_id,
                e
            );
            return Err(anyhow::anyhow!(
                "Failed to get workspace info for project [{}]: {:?}",
                project_id,
                e
            ));
        }
    };

    // Free has no Signals, so nothing to meter or warn about.
    if project_info.tier_name.is_free() {
        return Ok(());
    }

    let workspace_id = project_info.workspace_id;
    let billing_start = current_billing_period_start(project_info.reset_time);
    let cache_key = signal_cost_cache_key(workspace_id, billing_start);

    // Increment even when no limit is set, so a counter seeded earlier stays
    // current if a limit is added later in its TTL.
    let incremented = if cost_micro_usd > 0 {
        match cache.increment_if_exists(&cache_key, cost_micro_usd).await {
            Ok(value) => value,
            Err(e) => {
                log::warn!(
                    "Failed to increment signal cost for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
                None
            }
        }
    } else {
        None
    };

    let has_signal_cost_warnings =
        match get_usage_warnings(db.clone(), cache.clone(), workspace_id).await {
            Ok(warnings) => warnings
                .iter()
                .any(|w| w.usage_item == UsageItem::SignalCost),
            Err(e) => {
                log::warn!(
                    "Failed to fetch usage warnings for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
                false
            }
        };
    if project_info.signal_cost_hard_limit_micro_usd.is_none() && !has_signal_cost_warnings {
        return Ok(());
    }

    let current_cost = match incremented {
        Some(cost) => cost,
        None => match get_workspace_signal_cost(clickhouse, &cache, &project_info).await {
            Ok(cost) => cost,
            Err(e) => {
                log::error!(
                    "Failed to get workspace signal cost for project [{}]: {:?}",
                    project_id,
                    e
                );
                return Ok(());
            }
        },
    };

    check_soft_limits(
        db.clone(),
        cache.clone(),
        queue.clone(),
        workspace_id,
        project_info.reset_time,
        UsageItem::SignalCost,
        current_cost,
        &project_info.tier_name,
        project_info.trialing,
    )
    .await;

    check_notify_hard_limit(
        db,
        cache,
        queue,
        workspace_id,
        project_info.reset_time,
        UsageItem::SignalCost,
        current_cost,
        project_info.signal_cost_hard_limit_micro_usd,
    )
    .await;

    Ok(())
}

/// Check soft limits (usage warnings) against the current usage value and enqueue
/// notifications for any warnings that have not yet been sent this billing cycle.
#[allow(clippy::too_many_arguments)]
async fn check_soft_limits(
    db: Arc<DB>,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    workspace_id: Uuid,
    reset_time: DateTime<Utc>,
    usage_item: UsageItem,
    current_value: i64,
    tier_name: &WorkspaceTierName,
    trialing: bool,
) {
    let warnings = match get_usage_warnings(db.clone(), cache.clone(), workspace_id).await {
        Ok(w) => w,
        Err(e) => {
            log::warn!(
                "Failed to fetch usage warnings for workspace [{}]: {:?}",
                workspace_id,
                e
            );
            return;
        }
    };

    let billing_start = current_billing_period_start(reset_time);

    for warning in warnings.iter().filter(|w| w.usage_item == usage_item) {
        if current_value < warning.limit_value {
            continue;
        }

        if warning.last_notified_at.is_some_and(|t| t >= billing_start) {
            // already notified this billing cycle
            continue;
        }

        send_soft_limit_notification(
            db.clone(),
            cache.clone(),
            queue.clone(),
            workspace_id,
            warning.id,
            &usage_item,
            warning.limit_value,
            tier_name,
            trialing,
        )
        .await;
    }
}

/// Build and enqueue a soft-limit notification for workspace owners.
/// Deduplication is handled on the notification-worker side via a short-lived cache
/// lock, so this function simply constructs the message and pushes it to the queue.
#[allow(clippy::too_many_arguments)]
async fn send_soft_limit_notification(
    db: Arc<DB>,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    workspace_id: Uuid,
    warning_id: Uuid,
    usage_item: &UsageItem,
    limit_value: i64,
    tier_name: &WorkspaceTierName,
    trialing: bool,
) {
    let workspace_name = match usage_warnings::get_workspace_name(&db.pool, workspace_id).await {
        Ok(name) => name,
        Err(e) => {
            log::warn!(
                "Failed to get workspace name for [{}]: {:?}",
                workspace_id,
                e
            );
            "Your workspace".to_string()
        }
    };

    let (usage_label, formatted_limit) = format_usage_item(usage_item, limit_value);

    let usage_item_str = usage_item.to_string();

    let tier_included = match usage_item {
        UsageItem::Bytes => tier_name.included_bytes(),
        UsageItem::SignalCost => tier_name.included_signal_cost_micro_usd(),
    };
    let at_tier_included_allowance = tier_included == Some(limit_value);
    let overage_billable =
        !trialing && matches!(tier_name, WorkspaceTierName::Hobby | WorkspaceTierName::Pro);

    let notification_message = NotificationMessage {
        definition_type: NotificationDefinitionType::UsageWarning,
        definition_id: warning_id,
        workspace_id,
        project_id: None,
        notifications: vec![NotificationKind::UsageWarning {
            workspace_name,
            usage_label,
            formatted_limit,
            usage_item: usage_item_str,
            at_tier_included_allowance,
            tier_display_name: tier_name.display_name().to_string(),
            overage_billable,
        }],
    };

    match notifications::push_to_notification_queue(notification_message, queue).await {
        Err(e) => {
            log::error!(
                "Failed to push soft limit notification for workspace [{}] warning [{}]: {:?}",
                workspace_id,
                warning_id,
                e
            );
        }
        Ok(()) => {
            log::info!(
                "Pushed soft limit notification for workspace [{}], item={}, limit={}",
                workspace_id,
                usage_item,
                limit_value
            );
            // Message is now durably queued. Eagerly update DB and evict the warnings
            // cache so ingestion workers don't re-enqueue for the same billing cycle.
            if let Err(e) = usage_warnings::mark_warning_as_notified(&db.pool, warning_id).await {
                log::error!(
                    "Failed to update last_notified_at for warning [{}]: {:?}",
                    warning_id,
                    e
                );
            }
            let cache_key = format!("{WORKSPACE_USAGE_WARNINGS_CACHE_KEY}:{workspace_id}");
            if let Err(e) = cache.remove(&cache_key).await {
                log::warn!(
                    "Failed to evict warnings cache for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
            }
        }
    }
}

/// Check the hard limit and enqueue a notification the first time it is reached
/// in a billing cycle.
#[allow(clippy::too_many_arguments)]
async fn check_notify_hard_limit(
    db: Arc<DB>,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
    workspace_id: Uuid,
    reset_time: DateTime<Utc>,
    usage_item: UsageItem,
    current_value: i64,
    effective_limit: Option<i64>,
) {
    let limit = match effective_limit {
        Some(l) => l,
        None => return,
    };
    if current_value < limit {
        return;
    }

    let billing_start = current_billing_period_start(reset_time);
    let cache_key = format!("{HARD_LIMIT_NOTIFIED_CACHE_KEY}:{workspace_id}:{usage_item}");

    // Hot path: an over-limit workspace runs this on every blocked request, so
    // short-circuit on a cached last_notified_at before touching Postgres. Only
    // the suppressing state ("already notified this cycle") is ever cached —
    // caching "not notified" would widen the duplicate-enqueue race window from
    // milliseconds to the cache TTL, past what the consumer-side send lock covers.
    if let Ok(Some(t)) = cache.get::<DateTime<Utc>>(&cache_key).await {
        if t >= billing_start {
            return;
        }
    }

    match usage_warnings::get_hard_limit_last_notified_at(&db.pool, workspace_id, &usage_item).await
    {
        Ok(Some(t)) if t >= billing_start => {
            // Already notified for this billing cycle; seed the cache so subsequent
            // blocked requests skip the DB read.
            if let Err(e) = cache
                .insert_with_ttl(&cache_key, t, HARD_LIMIT_NOTIFIED_CACHE_TTL_SECONDS)
                .await
            {
                log::warn!(
                    "Failed to cache hard-limit last_notified_at for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
            }
            return;
        }
        Ok(_) => {}
        Err(e) => {
            // Don't risk emailing on every batch if the lookup is unhealthy.
            log::warn!(
                "Failed to read hard-limit last_notified_at for workspace [{}]: {:?}",
                workspace_id,
                e
            );
            return;
        }
    }

    let workspace_name = match usage_warnings::get_workspace_name(&db.pool, workspace_id).await {
        Ok(name) => name,
        Err(e) => {
            log::warn!(
                "Failed to get workspace name for [{}]: {:?}",
                workspace_id,
                e
            );
            "Your workspace".to_string()
        }
    };

    let (usage_label, formatted_limit) = format_usage_item(&usage_item, limit);

    let notification_message = NotificationMessage {
        definition_type: NotificationDefinitionType::UsageHardLimit,
        definition_id: workspace_id,
        workspace_id,
        project_id: None,
        notifications: vec![NotificationKind::UsageHardLimit {
            workspace_name,
            usage_label,
            formatted_limit,
            usage_item: usage_item.to_string(),
        }],
    };

    match notifications::push_to_notification_queue(notification_message, queue).await {
        Err(e) => {
            log::error!(
                "Failed to push hard limit notification for workspace [{}]: {:?}",
                workspace_id,
                e
            );
        }
        Ok(()) => {
            log::info!(
                "Pushed hard limit notification for workspace [{}], item={}, limit={}",
                workspace_id,
                usage_item,
                limit
            );
            // Message is now durably queued. Eagerly stamp last_notified_at so
            // ingestion workers don't re-enqueue for the same billing cycle.
            if let Err(e) =
                usage_warnings::mark_hard_limit_as_notified(&db.pool, workspace_id, &usage_item)
                    .await
            {
                log::error!(
                    "Failed to update hard-limit last_notified_at for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
            } else if let Err(e) = cache
                .insert_with_ttl(
                    &cache_key,
                    Utc::now(),
                    HARD_LIMIT_NOTIFIED_CACHE_TTL_SECONDS,
                )
                .await
            {
                log::warn!(
                    "Failed to cache hard-limit last_notified_at for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
            }
        }
    }
}

fn format_usage_item(usage_item: &UsageItem, limit_value: i64) -> (String, String) {
    match usage_item {
        UsageItem::Bytes => {
            let gb = limit_value as f64 / (1024.0 * 1024.0 * 1024.0);
            let formatted = if gb >= 1.0 {
                format!("{:.2} GB", gb)
            } else {
                format!("{:.2} MB", gb * 1024.0)
            };
            ("Data ingestion".to_string(), formatted)
        }
        UsageItem::SignalCost => {
            // limit_value is in micro-USD (1e-6 USD); render as dollars.
            let dollars = limit_value as f64 / 1_000_000.0;
            ("Signals cost".to_string(), format!("${:.2}", dollars))
        }
    }
}

/// Fetch usage warnings for a workspace, using a short-lived cache to avoid
/// hitting the database on every ingestion batch.
async fn get_usage_warnings(
    db: Arc<DB>,
    cache: Arc<Cache>,
    workspace_id: Uuid,
) -> Result<Vec<usage_warnings::UsageWarning>> {
    let cache_key = format!("{WORKSPACE_USAGE_WARNINGS_CACHE_KEY}:{workspace_id}");

    match cache
        .get::<Vec<usage_warnings::UsageWarning>>(&cache_key)
        .await
    {
        Ok(Some(cached)) => Ok(cached),
        Ok(None) | Err(_) => {
            let warnings =
                usage_warnings::get_usage_warnings_for_workspace(&db.pool, workspace_id).await?;

            if let Err(e) = cache
                .insert_with_ttl(
                    &cache_key,
                    warnings.clone(),
                    USAGE_WARNINGS_CACHE_TTL_SECONDS,
                )
                .await
            {
                log::warn!(
                    "Failed to cache usage warnings for workspace [{}]: {:?}",
                    workspace_id,
                    e
                );
            }

            Ok(warnings)
        }
    }
}

pub async fn get_workspace_info_for_project_id(
    db: Arc<DB>,
    cache: Arc<Cache>,
    project_id: Uuid,
) -> Result<Option<ProjectWithWorkspaceBillingInfo>> {
    let cache_key = format!("{PROJECT_CACHE_KEY}:{project_id}");
    let cache_res = cache
        .get::<ProjectWithWorkspaceBillingInfo>(&cache_key)
        .await;
    match cache_res {
        Ok(Some(info)) => Ok(Some(info)),
        Ok(None) | Err(_) => {
            let info =
                db::projects::get_project_and_workspace_billing_info(&db.pool, &project_id).await?;
            if let Some(ref info) = info {
                if let Err(e) = cache
                    .insert_with_ttl::<ProjectWithWorkspaceBillingInfo>(
                        &cache_key,
                        info.clone(),
                        PROJECT_CACHE_TTL_SECONDS,
                    )
                    .await
                {
                    log::error!("Failed to insert project info into cache: {:?}", e);
                }
            }
            Ok(info)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[cfg(feature = "signals")]
    use chrono::TimeZone;
    use sqlx::PgPool;
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::any};

    use super::*;
    use crate::{cache::in_memory::InMemoryCache, mq::tokio_mpsc::TokioMpscQueue};

    const USAGE_LIMIT: i64 = 1_000;

    struct Fixture {
        db: Arc<DB>,
        cache: Arc<Cache>,
        queue: Arc<MessageQueue>,
        project_id: Uuid,
        usage_key: String,
    }

    /// Workspace capped at `USAGE_LIMIT`. Billing info and warnings are pre-cached, so
    /// the lazy pool is never connected unless a test crosses the limit.
    async fn fixture() -> Fixture {
        let project_id = Uuid::new_v4();
        let workspace_id = Uuid::new_v4();
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        cache
            .insert(
                &format!("{PROJECT_CACHE_KEY}:{project_id}"),
                ProjectWithWorkspaceBillingInfo {
                    id: project_id,
                    name: "project".to_string(),
                    workspace_id,
                    tier_name: WorkspaceTierName::Free,
                    reset_time: Utc::now(),
                    workspace_project_ids: vec![project_id],
                    bytes_limit: USAGE_LIMIT,
                    custom_bytes_limit: None,
                    signal_cost_hard_limit_micro_usd: None,
                    trialing: false,
                    settings: Default::default(),
                },
            )
            .await
            .unwrap();
        cache
            .insert(
                &format!("{WORKSPACE_USAGE_WARNINGS_CACHE_KEY}:{workspace_id}"),
                Vec::<usage_warnings::UsageWarning>::new(),
            )
            .await
            .unwrap();

        Fixture {
            db: Arc::new(DB {
                pool: PgPool::connect_lazy("postgres://127.0.0.1:1/unused").unwrap(),
            }),
            cache,
            queue: Arc::new(MessageQueue::TokioMpsc(TokioMpscQueue::new())),
            project_id,
            usage_key: format!("{WORKSPACE_BYTES_USAGE_CACHE_KEY}:{workspace_id}"),
        }
    }

    fn clickhouse_at(url: impl Into<String>) -> clickhouse::Client {
        clickhouse::Client::default()
            .with_url(url)
            .with_validation(false)
            .with_compression(clickhouse::Compression::None)
    }

    fn unreachable_clickhouse() -> clickhouse::Client {
        clickhouse_at("http://127.0.0.1:1")
    }

    /// Stand-in answering any query with a single RowBinary UInt64.
    async fn clickhouse_reporting_usage(bytes: u64) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.to_le_bytes()))
            .mount(&server)
            .await;
        server
    }

    /// Moves the paused clock an hour on, well inside the full usage TTL, and lets
    /// the cache's TTL timers fire.
    async fn advance_one_hour() {
        // TTL timers are spawned tasks that start counting on their first poll.
        tokio::task::yield_now().await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(60 * 60)).await;
        tokio::task::yield_now().await;
    }

    #[tokio::test]
    async fn limit_check_recovers_from_failed_usage_query() {
        let f = fixture().await;

        let exceeded = get_workspace_bytes_limit_exceeded(
            f.db.clone(),
            unreachable_clickhouse(),
            f.cache.clone(),
            f.queue.clone(),
            f.project_id,
        )
        .await
        .unwrap();
        assert!(!exceeded, "a failed usage query fails open");

        advance_one_hour().await;
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), None);
    }

    #[tokio::test]
    async fn usage_update_recovers_from_failed_usage_query() {
        let f = fixture().await;

        update_workspace_bytes_ingested(
            f.db.clone(),
            unreachable_clickhouse(),
            f.cache.clone(),
            f.queue.clone(),
            f.project_id,
            100,
        )
        .await
        .unwrap();
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), Some(0));

        // A later batch counts up from the placeholder but must not extend its life.
        update_workspace_bytes_ingested(
            f.db.clone(),
            unreachable_clickhouse(),
            f.cache.clone(),
            f.queue.clone(),
            f.project_id,
            100,
        )
        .await
        .unwrap();
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), Some(100));

        advance_one_hour().await;
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), None);
    }

    #[tokio::test]
    async fn usage_update_expires_a_recreated_usage_key() {
        let f = fixture().await;
        // State left when the entry expires between get() and increment(): no TTL.
        f.cache.insert::<i64>(&f.usage_key, 0).await.unwrap();

        update_workspace_bytes_ingested(
            f.db.clone(),
            unreachable_clickhouse(),
            f.cache.clone(),
            f.queue.clone(),
            f.project_id,
            100,
        )
        .await
        .unwrap();
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), Some(100));

        advance_one_hour().await;
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), None);
    }

    #[tokio::test]
    async fn successful_usage_query_is_cached_for_the_full_ttl() {
        let f = fixture().await;
        let server = clickhouse_reporting_usage(100).await;

        let exceeded = get_workspace_bytes_limit_exceeded(
            f.db.clone(),
            clickhouse_at(server.uri()),
            f.cache.clone(),
            f.queue.clone(),
            f.project_id,
        )
        .await
        .unwrap();
        assert!(!exceeded);

        advance_one_hour().await;
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), Some(100));
    }

    #[tokio::test]
    async fn late_failed_usage_seed_keeps_the_live_total() {
        let f = fixture().await;
        // Another request seeded first, and batches counted up while this query was failing.
        f.cache.insert::<i64>(&f.usage_key, 500).await.unwrap();

        let bytes = seed_workspace_bytes_usage(
            unreachable_clickhouse(),
            &f.cache,
            &f.usage_key,
            vec![f.project_id],
            Utc::now(),
            f.project_id,
        )
        .await;

        assert_eq!(bytes, 500);
        assert_eq!(f.cache.get::<i64>(&f.usage_key).await.unwrap(), Some(500));
    }

    fn billing_info(
        tier_name: WorkspaceTierName,
        trialing: bool,
    ) -> ProjectWithWorkspaceBillingInfo {
        ProjectWithWorkspaceBillingInfo {
            id: Uuid::nil(),
            name: "p".into(),
            workspace_id: Uuid::nil(),
            tier_name,
            reset_time: Utc::now(),
            workspace_project_ids: vec![],
            bytes_limit: 3 * 1024i64.pow(3),
            custom_bytes_limit: None,
            signal_cost_hard_limit_micro_usd: None,
            trialing,
            settings: Default::default(),
        }
    }

    #[test]
    fn trial_ingests_past_the_data_allowance() {
        let trial = billing_info(WorkspaceTierName::Hobby, true);
        assert!(!is_capped_at_allowance(&trial));
        assert_eq!(get_effective_bytes_limit(&trial), None);

        let with_custom_limit = ProjectWithWorkspaceBillingInfo {
            custom_bytes_limit: Some(50 * 1024i64.pow(3)),
            ..billing_info(WorkspaceTierName::Hobby, true)
        };
        assert_eq!(
            get_effective_bytes_limit(&with_custom_limit),
            Some(50 * 1024i64.pow(3))
        );
    }

    #[test]
    fn free_stays_capped_at_the_tier_allowance() {
        let free = billing_info(WorkspaceTierName::Free, false);
        assert!(is_capped_at_allowance(&free));
        assert_eq!(get_effective_bytes_limit(&free), Some(free.bytes_limit));
    }

    /// A new billing period (rollover, or a `reset_time` change on checkout or
    /// tier switch) must start a fresh counter rather than reuse the old total.
    #[cfg(feature = "signals")]
    #[test]
    fn signal_cost_cache_key_changes_with_the_billing_period() {
        let workspace_id = Uuid::from_u128(1);
        let june = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let july = Utc.with_ymd_and_hms(2026, 7, 1, 0, 0, 0).unwrap();

        assert_eq!(
            signal_cost_cache_key(workspace_id, june),
            format!("workspace_signal_cost:{workspace_id}:{}", june.timestamp())
        );
        assert_ne!(
            signal_cost_cache_key(workspace_id, june),
            signal_cost_cache_key(workspace_id, july)
        );
        assert_ne!(
            signal_cost_cache_key(workspace_id, june),
            signal_cost_cache_key(Uuid::from_u128(2), june)
        );
    }

    #[test]
    fn only_scale_includes_signals_usage() {
        assert_eq!(
            WorkspaceTierName::Pro.included_signal_cost_micro_usd(),
            Some(50_000_000)
        );
        assert_eq!(
            WorkspaceTierName::Hobby.included_signal_cost_micro_usd(),
            None
        );
        assert_eq!(
            WorkspaceTierName::Free.included_signal_cost_micro_usd(),
            None
        );
    }
}

use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use crate::project_api_keys::hash_api_key;
use crate::{
    cache::{
        Cache, CacheTrait,
        keys::{PROJECT_API_KEY_CACHE_KEY, PROJECT_API_KEY_LAST_USED_CACHE_KEY},
    },
    db::{self, project_api_keys::ProjectApiKey},
};

const PROJECT_API_KEY_TTL: u64 = 86400; // seconds == 1 day
/// Resolution of `project_api_keys.last_used_at`: at most one write per key per interval.
const LAST_USED_INTERVAL_SECS: u64 = 60;

/// Keys this instance already sent through the shared claim this interval, so
/// the auth hot path costs no Redis call beyond the key lookup.
static LAST_USED_SEEN: LazyLock<moka::sync::Cache<Uuid, ()>> = LazyLock::new(|| {
    moka::sync::Cache::builder()
        .max_capacity(100_000)
        .time_to_live(Duration::from_secs(LAST_USED_INTERVAL_SECS))
        .build()
});

pub async fn get_api_key_from_raw_value(
    pool: &PgPool,
    cache: Arc<Cache>,
    raw_api_key: String,
) -> anyhow::Result<ProjectApiKey> {
    let api_key_hash = hash_api_key(&raw_api_key);
    let cache_key = format!("{PROJECT_API_KEY_CACHE_KEY}:{api_key_hash}");
    let cache_res = cache.get::<ProjectApiKey>(&cache_key).await;
    let (api_key, from_cache) = match cache_res {
        Ok(Some(api_key)) if !api_key.id.is_nil() => (api_key, true),
        Ok(_) | Err(_) => (
            db::project_api_keys::get_api_key(pool, &api_key_hash).await?,
            false,
        ),
    };

    if !from_cache {
        let _ = cache
            .insert_with_ttl::<ProjectApiKey>(&cache_key, api_key.clone(), PROJECT_API_KEY_TTL)
            .await;
    }

    // Expired keys are kept in DB and cache; expiry is enforced on every call.
    if let Some(expires_at) = api_key.expires_at
        && Utc::now() > expires_at
    {
        return Err(anyhow::anyhow!("project API key expired"));
    }

    record_last_used(pool, cache, &api_key);

    Ok(api_key)
}

/// Fire-and-forget, so a slow write never delays auth. The shared claim keeps
/// it to one write per key per interval across all instances.
fn record_last_used(pool: &PgPool, cache: Arc<Cache>, api_key: &ProjectApiKey) {
    if !LAST_USED_SEEN.entry(api_key.id).or_insert(()).is_fresh() {
        return;
    }
    let pool = pool.clone();
    let project_id = api_key.project_id;
    let key_id = api_key.id;
    tokio::spawn(async move {
        let claim_key = format!("{PROJECT_API_KEY_LAST_USED_CACHE_KEY}:{key_id}");
        // A cache error still writes: the local check already bounds the rate.
        if let Ok(false) = cache
            .try_acquire_lock(&claim_key, LAST_USED_INTERVAL_SECS)
            .await
        {
            return;
        }
        if let Err(e) = db::project_api_keys::set_last_used_now(&pool, project_id, key_id).await {
            log::error!("Failed to record last use of project API key {key_id}: {e:?}");
        }
    });
}

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::result::Result;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

use super::{CacheError, CacheTrait};

const DEFAULT_CACHE_SIZE: u64 = 100;
pub struct InMemoryCache {
    cache: moka::future::Cache<String, Vec<u8>>,
    locks: Arc<RwLock<HashMap<String, tokio::time::Instant>>>,
    sorted_sets: Arc<RwLock<HashMap<String, HashSet<String>>>>,
}

impl InMemoryCache {
    pub fn new(capacity: Option<u64>) -> Self {
        Self {
            cache: moka::future::Cache::new(capacity.unwrap_or(DEFAULT_CACHE_SIZE)),
            locks: Arc::new(RwLock::new(HashMap::new())),
            sorted_sets: Arc::new(RwLock::new(HashMap::new())),
        }
    }
}

impl CacheTrait for InMemoryCache {
    async fn get<T>(&self, key: &str) -> Result<Option<T>, CacheError>
    where
        T: for<'de> Deserialize<'de>,
    {
        let Some(bytes) = self.cache.get(key).await else {
            return Ok(None);
        };

        let value = serde_json::from_slice(&bytes).map_err(|e| CacheError::SerDeError(e))?;
        Ok(Some(value))
    }

    async fn insert<T>(&self, key: &str, value: T) -> Result<(), CacheError>
    where
        T: Serialize + Send,
    {
        let bytes = serde_json::to_vec(&value).map_err(|e| CacheError::SerDeError(e))?;
        self.cache.insert(String::from(key), bytes).await;
        Ok(())
    }

    async fn remove(&self, key: &str) -> Result<(), CacheError> {
        self.cache.remove(key).await;
        Ok(())
    }

    async fn set_ttl(&self, key: &str, seconds: u64) -> Result<(), CacheError> {
        let key = String::from(key);
        let cache = self.cache.clone();
        tokio::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(seconds)).await;
            cache.invalidate(&key).await;
        });
        Ok(())
    }

    async fn insert_with_ttl<T>(&self, key: &str, value: T, seconds: u64) -> Result<(), CacheError>
    where
        T: Serialize + Send,
    {
        self.insert(key, value).await?;
        self.set_ttl(key, seconds).await?;
        Ok(())
    }

    async fn batch_insert_with_ttl<T>(
        &self,
        entries: &[(&str, T)],
        seconds: u64,
    ) -> Result<(), CacheError>
    where
        T: Serialize + Sync,
    {
        for (key, value) in entries {
            let bytes = serde_json::to_vec(value).map_err(|e| CacheError::SerDeError(e))?;
            self.cache.insert(String::from(*key), bytes).await;
            self.set_ttl(key, seconds).await?;
        }
        Ok(())
    }

    async fn increment(&self, key: &str, amount: i64) -> Result<i64, CacheError> {
        // Note: This is not truly atomic for in-memory cache, but should be fine for dev/testing.
        // Production should use Redis where increment is atomic.
        // Like Redis INCRBY, this creates the key with value=0 if it doesn't exist
        let current_value: i64 = match self.cache.get(key).await {
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|e| CacheError::SerDeError(e))?,
            None => 0,
        };

        let new_value = current_value + amount;
        let new_bytes = serde_json::to_vec(&new_value).map_err(|e| CacheError::SerDeError(e))?;

        self.cache.insert(String::from(key), new_bytes).await;
        Ok(new_value)
    }

    async fn increment_if_exists(&self, key: &str, amount: i64) -> Result<Option<i64>, CacheError> {
        // Not atomic, like `increment`. The TTL survives because `set_ttl`'s
        // invalidation timer fires by key, regardless of later inserts.
        let Some(current) = self.get::<i64>(key).await? else {
            return Ok(None);
        };
        let new_value = current + amount;
        self.insert(key, new_value).await?;
        Ok(Some(new_value))
    }

    async fn raise_with_ttl(&self, key: &str, value: i64, seconds: u64) -> Result<i64, CacheError> {
        // Not atomic, like `increment`. A value that isn't a number is replaced.
        let current = self.get::<i64>(key).await.ok().flatten();
        let new_value = current.map_or(value, |current| current.max(value));
        self.insert_with_ttl(key, new_value, seconds).await?;
        Ok(new_value)
    }

    async fn insert_with_ttl_if_absent<T>(
        &self,
        key: &str,
        value: T,
        seconds: u64,
    ) -> Result<bool, CacheError>
    where
        T: Serialize + Send,
    {
        let bytes = serde_json::to_vec(&value).map_err(|e| CacheError::SerDeError(e))?;
        // moka runs at most one initializer per key, the analogue of SET NX.
        let entry = self
            .cache
            .entry(String::from(key))
            .or_insert_with(async move { bytes })
            .await;
        if !entry.is_fresh() {
            return Ok(false);
        }
        self.set_ttl(key, seconds).await?;
        Ok(true)
    }

    async fn try_acquire_lock(&self, key: &str, ttl_seconds: u64) -> Result<bool, CacheError> {
        let mut locks = self.locks.write().await;
        let now = tokio::time::Instant::now();
        let expiry = now + Duration::from_secs(ttl_seconds);

        // Clean up expired locks
        locks.retain(|_, &mut expires_at| expires_at > now);

        // Try to acquire lock
        if locks.contains_key(key) {
            Ok(false)
        } else {
            locks.insert(key.to_string(), expiry);
            Ok(true)
        }
    }

    async fn renew_lock(&self, key: &str, ttl_seconds: u64) -> Result<bool, CacheError> {
        let mut locks = self.locks.write().await;
        let now = tokio::time::Instant::now();
        // Drop expired locks first so a stale entry can't be "renewed".
        locks.retain(|_, &mut expires_at| expires_at > now);
        match locks.get_mut(key) {
            Some(expiry) => {
                *expiry = now + Duration::from_secs(ttl_seconds);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    async fn release_lock(&self, key: &str) -> Result<(), CacheError> {
        let mut locks = self.locks.write().await;
        locks.remove(key);
        Ok(())
    }

    async fn zadd(&self, key: &str, _score: f64, member: &str) -> Result<(), CacheError> {
        let mut sets = self.sorted_sets.write().await;
        sets.entry(key.to_string())
            .or_insert_with(HashSet::new)
            .insert(member.to_string());
        Ok(())
    }

    async fn pipe_zadd(&self, key: &str, members: &[String]) -> Result<(), CacheError> {
        for member in members {
            self.zadd(key, 0.0, member).await?;
        }
        Ok(())
    }

    async fn exists(&self, key: &str) -> Result<bool, CacheError> {
        // Check both regular cache and sorted sets
        let in_cache = self.cache.get(key).await.is_some();
        let in_sorted_sets = self.sorted_sets.read().await.contains_key(key);
        Ok(in_cache || in_sorted_sets)
    }

    async fn batch_exists(&self, keys: &[&str]) -> Result<Vec<bool>, CacheError> {
        let mut found = Vec::with_capacity(keys.len());
        for key in keys {
            found.push(self.exists(key).await?);
        }
        Ok(found)
    }

    fn is_healthy(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absent key stays absent: an increment must not create a counter that
    /// was never seeded (it would carry no TTL and never be re-seeded).
    #[tokio::test]
    async fn raise_with_ttl_never_lowers() {
        let cache = InMemoryCache::new(None);
        assert_eq!(cache.raise_with_ttl("k", 2, 60).await.unwrap(), 2);
        assert_eq!(cache.raise_with_ttl("k", 1, 60).await.unwrap(), 2);
        assert_eq!(cache.raise_with_ttl("k", 3, 60).await.unwrap(), 3);
        assert_eq!(cache.get::<u32>("k").await.unwrap(), Some(3));
    }

    #[tokio::test]
    async fn increment_if_exists_skips_an_absent_key() {
        let cache = InMemoryCache::new(None);

        assert_eq!(cache.increment_if_exists("k", 5).await.unwrap(), None);
        assert!(!cache.exists("k").await.unwrap());
        assert_eq!(cache.get::<i64>("k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn increment_if_exists_adds_to_a_present_key() {
        let cache = InMemoryCache::new(None);
        cache.insert_with_ttl("k", 10i64, 60).await.unwrap();

        assert_eq!(cache.increment_if_exists("k", 5).await.unwrap(), Some(15));
        assert_eq!(cache.get::<i64>("k").await.unwrap(), Some(15));
    }

    /// The seed's TTL must still expire the key after increments.
    #[tokio::test]
    async fn increment_if_exists_keeps_the_ttl() {
        let cache = InMemoryCache::new(None);
        cache.insert_with_ttl("k", 10i64, 1).await.unwrap();
        cache.increment_if_exists("k", 5).await.unwrap();

        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        assert_eq!(cache.get::<i64>("k").await.unwrap(), None);
        assert_eq!(cache.increment_if_exists("k", 5).await.unwrap(), None);
    }

    /// A second seed must not overwrite a counter that may already hold increments.
    #[tokio::test]
    async fn insert_with_ttl_if_absent_never_overwrites() {
        let cache = InMemoryCache::new(None);

        assert!(
            cache
                .insert_with_ttl_if_absent("k", 10i64, 1)
                .await
                .unwrap()
        );
        cache.increment_if_exists("k", 5).await.unwrap();
        assert!(
            !cache
                .insert_with_ttl_if_absent("k", 99i64, 60)
                .await
                .unwrap()
        );
        assert_eq!(cache.get::<i64>("k").await.unwrap(), Some(15));

        // The first write's TTL still applies.
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        assert_eq!(cache.get::<i64>("k").await.unwrap(), None);
    }

    /// `acquire_lock_waiting` gives up with `Ok(false)` once `wait` passes, and
    /// takes the lock as soon as the holder releases it.
    #[tokio::test]
    async fn acquire_lock_waiting_times_out_or_takes_a_released_lock() {
        let cache = Arc::new(InMemoryCache::new(None));
        let poll = std::time::Duration::from_millis(5);
        assert!(cache.try_acquire_lock("k", 60).await.unwrap());

        let waited = cache
            .acquire_lock_waiting("k", 60, std::time::Duration::from_millis(30), poll)
            .await;
        assert!(!waited.unwrap());

        let holder = cache.clone();
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            holder.release_lock("k").await.unwrap();
        });
        let waited = cache
            .acquire_lock_waiting("k", 60, std::time::Duration::from_secs(5), poll)
            .await;
        assert!(waited.unwrap());
        release.await.unwrap();
    }
}

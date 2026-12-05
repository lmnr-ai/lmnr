use std::sync::Arc;

use redis::{AsyncCommands, RedisResult};
use serde::{Deserialize, Serialize};

use super::{CacheError, CacheTrait, LockClaim, connection::ResilientRedisConnection};

/// TTL of the per-key lock behind `increment_if_exists`. Held for a few round
/// trips only; short so a holder that dies mid-call doesn't keep writers off the key.
const INCREMENT_IF_EXISTS_LOCK_TTL_SECONDS: u64 = 1;
/// Expiry `increment_if_exists` gives a key it finds without a TTL.
const UNEXPIRING_KEY_BACKSTOP_TTL_SECONDS: u64 = 1;
/// `raise_with_ttl`: writes the value when the key is absent, not a number, or
/// lower; only refreshes the TTL otherwise.
const RAISE_WITH_TTL_SCRIPT: &str = r#"
local current = tonumber(redis.call('GET', KEYS[1]))
local value = tonumber(ARGV[1])
if current == nil or value > current then
  redis.call('SET', KEYS[1], ARGV[1], 'EX', ARGV[2])
  return value
end
redis.call('EXPIRE', KEYS[1], ARGV[2])
return current
"#;

pub struct RedisCache {
    connection: Arc<ResilientRedisConnection>,
}

impl RedisCache {
    pub fn new(connection: Arc<ResilientRedisConnection>) -> Self {
        Self { connection }
    }

    fn on_error(&self, op: &str, err: &redis::RedisError) {
        log::error!("Redis {} error: {}", op, err);
        self.connection.notify_error();
    }

    /// Body of `increment_if_exists`, run under its lock.
    async fn increment_existing(&self, key: &str, amount: i64) -> RedisResult<Option<i64>> {
        let mut connection = self.connection.current_clone();

        // -2: absent. -1: present without a TTL. Otherwise milliseconds left,
        // which is 0 in the key's last millisecond.
        let ttl_before: i64 = connection.pttl(key).await?;
        if ttl_before == -2 {
            return Ok(None);
        }

        // EXPIRE NX only touches a key without a TTL, so a seeded counter keeps
        // its own, while one INCRBY just recreated can't outlive the backstop
        // even if the DEL below never runs.
        let (value, ttl_after): (i64, i64) = redis::pipe()
            .atomic()
            .incr(key, amount)
            .pttl(key)
            .cmd("EXPIRE")
            .arg(key)
            .arg(UNEXPIRING_KEY_BACKSTOP_TTL_SECONDS)
            .arg("NX")
            .ignore()
            .query_async(&mut connection)
            .await?;

        // No TTL after INCRBY: either it expired between the check and INCRBY
        // and was recreated holding only `amount`, or it never had one. Neither
        // is a seeded total, so drop it and let the next reader seed a fresh one.
        if ttl_after == -1 {
            if let Err(e) = connection.del::<_, ()>(key).await {
                log::warn!("Failed to drop unexpiring key [{}]: {}", key, e);
            }
            return Ok(None);
        }

        Ok(Some(value))
    }
}

impl CacheTrait for RedisCache {
    async fn get<T>(&self, key: &str) -> Result<Option<T>, CacheError>
    where
        T: for<'de> Deserialize<'de>,
    {
        let result: RedisResult<Vec<u8>> = self.connection.current_clone().get(key).await;
        match result {
            Ok(bytes) => {
                if bytes.is_empty() {
                    return Ok(None);
                }
                match serde_json::from_slice::<T>(&bytes) {
                    Ok(value) => Ok(Some(value)),
                    Err(e) => {
                        log::error!("Deserialization error: {}", e);
                        Err(CacheError::SerDeError(e))
                    }
                }
            }
            Err(e) => {
                self.on_error("get", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
    }

    async fn insert<T>(&self, key: &str, value: T) -> Result<(), CacheError>
    where
        T: Serialize + Send,
    {
        let bytes = match serde_json::to_vec(&value) {
            Ok(bytes) => bytes,
            Err(e) => {
                log::error!("Serialization error: {}", e);
                return Err(CacheError::SerDeError(e));
            }
        };

        self.connection
            .current_clone()
            .set::<_, Vec<u8>, ()>(String::from(key), bytes)
            .await
            .map_err(|e| {
                self.on_error("set", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;
        Ok(())
    }

    async fn remove(&self, key: &str) -> Result<(), CacheError> {
        self.connection
            .current_clone()
            .del::<_, ()>(String::from(key))
            .await
            .map_err(|e| {
                self.on_error("delete", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;
        Ok(())
    }

    async fn set_ttl(&self, key: &str, seconds: u64) -> Result<(), CacheError> {
        self.connection
            .current_clone()
            .expire::<_, ()>(String::from(key), seconds as i64)
            .await
            .map_err(|e| {
                self.on_error("expire", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;
        Ok(())
    }

    async fn insert_with_ttl<T>(&self, key: &str, value: T, seconds: u64) -> Result<(), CacheError>
    where
        T: Serialize + Send,
    {
        let bytes = match serde_json::to_vec(&value) {
            Ok(bytes) => bytes,
            Err(e) => {
                log::error!("Serialization error: {}", e);
                return Err(CacheError::SerDeError(e));
            }
        };

        self.connection
            .current_clone()
            .set_ex::<_, Vec<u8>, ()>(String::from(key), bytes, seconds)
            .await
            .map_err(|e| {
                self.on_error("set_ex", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;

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
        if entries.is_empty() {
            return Ok(());
        }

        let mut pipe = redis::pipe();
        for (key, value) in entries {
            let bytes = serde_json::to_vec(value).map_err(|e| {
                log::error!("Serialization error: {}", e);
                CacheError::SerDeError(e)
            })?;
            pipe.set_ex(*key, bytes, seconds).ignore();
        }

        let _: () = pipe
            .query_async(&mut self.connection.current_clone())
            .await
            .map_err(|e| {
                self.on_error("batch_set_ex", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;

        Ok(())
    }

    async fn increment(&self, key: &str, amount: i64) -> Result<i64, CacheError> {
        // Redis INCRBY creates the key (starting from 0) if it doesn't exist.
        // Callers needing miss-vs-hit semantics should get() first.
        let result: RedisResult<i64> = self.connection.current_clone().incr(key, amount).await;
        match result {
            Ok(new_value) => Ok(new_value),
            Err(e) => {
                self.on_error("increment", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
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
        let bytes = serde_json::to_vec(&value).map_err(|e| {
            log::error!("Serialization error: {}", e);
            CacheError::SerDeError(e)
        })?;

        let result: RedisResult<Option<String>> = redis::cmd("SET")
            .arg(key)
            .arg(bytes)
            .arg("NX")
            .arg("EX")
            .arg(seconds)
            .query_async(&mut self.connection.current_clone())
            .await;

        match result {
            Ok(written) => Ok(written.is_some()),
            Err(e) => {
                self.on_error("insert_with_ttl_if_absent", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
    }

    async fn increment_if_exists(&self, key: &str, amount: i64) -> Result<Option<i64>, CacheError> {
        let lock_key = format!("{key}:increment_lock");
        if !self
            .try_acquire_lock(&lock_key, INCREMENT_IF_EXISTS_LOCK_TTL_SECONDS)
            .await?
        {
            return Ok(None);
        }

        let result = self.increment_existing(key, amount).await;

        if let Err(e) = self.release_lock(&lock_key).await {
            log::warn!("Failed to release increment lock [{}]: {:?}", lock_key, e);
        }

        result.map_err(|e| {
            self.on_error("increment_if_exists", &e);
            CacheError::InternalError(anyhow::Error::from(e))
        })
    }

    async fn raise_with_ttl(&self, key: &str, value: i64, seconds: u64) -> Result<i64, CacheError> {
        let result: RedisResult<i64> = redis::Script::new(RAISE_WITH_TTL_SCRIPT)
            .key(key)
            .arg(value)
            .arg(seconds)
            .invoke_async(&mut self.connection.current_clone())
            .await;
        result.map_err(|e| {
            self.on_error("raise_with_ttl", &e);
            CacheError::InternalError(anyhow::Error::from(e))
        })
    }

    async fn try_acquire_lock(&self, key: &str, ttl_seconds: u64) -> Result<bool, CacheError> {
        let result: RedisResult<Option<String>> = redis::cmd("SET")
            .arg(key)
            .arg("locked")
            .arg("NX")
            .arg("EX")
            .arg(ttl_seconds)
            .query_async(&mut self.connection.current_clone())
            .await;

        match result {
            Ok(Some(_)) => Ok(true), // Lock acquired
            Ok(None) => Ok(false),   // Lock already held
            Err(e) => {
                self.on_error("try_acquire_lock", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
    }

    async fn try_acquire_lock_with_owner(
        &self,
        key: &str,
        owner: &str,
        ttl_seconds: u64,
    ) -> Result<LockClaim, CacheError> {
        // JSON-encoded so `get::<String>` round-trips the owner, matching how
        // `insert` writes every other value in this keyspace.
        let value = serde_json::to_vec(owner).map_err(CacheError::SerDeError)?;

        // GET makes SET return the PREVIOUS value, so one command answers both
        // "did I claim it" and "who holds it" — a separate `get` afterwards could
        // catch the holder mid-release and report nobody for a lock that is free.
        //
        // Needs Redis >= 7.0 (NX and GET were only allowed together there; 6.2
        // answers `ERR syntax error`). Our chart ships Valkey, which is 7.2.4 on
        // the compat version. A self-hoster pointing REDIS_URL at an older server
        // would degrade via the caller's fail-open path, not break.
        let result: RedisResult<Option<Vec<u8>>> = redis::cmd("SET")
            .arg(key)
            .arg(&value)
            .arg("NX")
            .arg("GET")
            .arg("EX")
            .arg(ttl_seconds)
            .query_async(&mut self.connection.current_clone())
            .await;

        match result {
            // No previous value: the key was absent, so the SET happened.
            Ok(None) => Ok(LockClaim::Acquired),
            // A previous value means NX rejected us — and a rejected SET applies
            // no EX, so a retrying contender can't extend the holder's deadline.
            Ok(Some(held)) => Ok(LockClaim::Held(serde_json::from_slice(&held).ok())),
            Err(e) => {
                self.on_error("try_acquire_lock_with_owner", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
    }

    async fn renew_lock(&self, key: &str, ttl_seconds: u64) -> Result<bool, CacheError> {
        // EXPIRE returns 1 when the timeout was set, 0 when the key no longer
        // exists (i.e. the lock already expired and we no longer own it).
        let result: RedisResult<bool> = self
            .connection
            .current_clone()
            .expire(key, ttl_seconds as i64)
            .await;

        match result {
            Ok(set) => Ok(set),
            Err(e) => {
                self.on_error("renew_lock", &e);
                Err(CacheError::InternalError(anyhow::Error::from(e)))
            }
        }
    }

    async fn release_lock(&self, key: &str) -> Result<(), CacheError> {
        let result: RedisResult<()> = self.connection.current_clone().del(key).await;
        result.map_err(|e| {
            self.on_error("release_lock", &e);
            CacheError::InternalError(anyhow::Error::from(e))
        })
    }

    async fn zadd(&self, key: &str, score: f64, member: &str) -> Result<(), CacheError> {
        let result: RedisResult<()> = redis::cmd("ZADD")
            .arg(key)
            .arg("NX")
            .arg(score)
            .arg(member)
            .query_async(&mut self.connection.current_clone())
            .await;

        result.map_err(|e| {
            self.on_error("zadd", &e);
            CacheError::InternalError(anyhow::Error::from(e))
        })
    }

    async fn pipe_zadd(&self, key: &str, members: &[String]) -> Result<(), CacheError> {
        if members.is_empty() {
            return Ok(());
        }

        let mut pipe = redis::pipe();

        for member in members {
            // score is 0.0 because we need only unique members not sorted set
            pipe.cmd("ZADD").arg(key).arg("NX").arg(0.0).arg(member);
        }

        let _: () = pipe
            .query_async(&mut self.connection.current_clone())
            .await
            .map_err(|e| {
                self.on_error("pipe_zadd", &e);
                CacheError::InternalError(anyhow::Error::from(e))
            })?;

        Ok(())
    }

    async fn exists(&self, key: &str) -> Result<bool, CacheError> {
        let result: RedisResult<bool> = self.connection.current_clone().exists(key).await;
        result.map_err(|e| {
            self.on_error("exists", &e);
            CacheError::InternalError(anyhow::Error::from(e))
        })
    }

    fn is_healthy(&self) -> bool {
        self.connection.is_connected()
    }
}

/// Against a live Redis: `REDIS_TEST_URL` (default `redis://localhost:6379`),
/// run with `-- --ignored`.
#[cfg(test)]
mod live_tests {
    use super::*;

    async fn cache() -> RedisCache {
        let url = std::env::var("REDIS_TEST_URL").unwrap_or("redis://localhost:6379".to_string());
        let client = redis::Client::open(url).unwrap();
        RedisCache::new(
            ResilientRedisConnection::connect(client, "test")
                .await
                .unwrap(),
        )
    }

    fn test_key(name: &str) -> String {
        format!("increment_if_exists_test:{name}:{}", uuid::Uuid::new_v4())
    }

    #[tokio::test]
    #[ignore]
    async fn raise_with_ttl_never_lowers_and_refreshes_the_ttl() {
        let cache = cache().await;
        let key = test_key("raise");

        assert_eq!(cache.raise_with_ttl(&key, 2, 60).await.unwrap(), 2);
        assert_eq!(cache.raise_with_ttl(&key, 3, 60).await.unwrap(), 3);
        assert_eq!(cache.raise_with_ttl(&key, 1, 120).await.unwrap(), 3);
        assert_eq!(cache.get::<u32>(&key).await.unwrap(), Some(3));
        let ttl: i64 = cache.connection.current_clone().ttl(&key).await.unwrap();
        assert!(ttl > 60, "the lower write still refreshes the TTL: {ttl}");
    }

    #[tokio::test]
    #[ignore]
    async fn increment_if_exists_skips_an_absent_key() {
        let cache = cache().await;
        let key = test_key("absent");

        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), None);
        assert!(!cache.exists(&key).await.unwrap());
    }

    #[tokio::test]
    #[ignore]
    async fn increment_if_exists_adds_and_keeps_the_ttl() {
        let cache = cache().await;
        let key = test_key("present");
        cache.insert_with_ttl(&key, 10i64, 60).await.unwrap();

        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), Some(15));
        assert_eq!(cache.get::<i64>(&key).await.unwrap(), Some(15));
        let ttl: i64 = cache.connection.current_clone().ttl(&key).await.unwrap();
        assert!((1..=60).contains(&ttl), "TTL must survive, got {ttl}");
        assert!(
            !cache
                .exists(&format!("{key}:increment_lock"))
                .await
                .unwrap(),
            "the lock must be released"
        );

        cache.remove(&key).await.unwrap();
    }

    /// A caller that finds the lock held gives up instead of waiting.
    #[tokio::test]
    #[ignore]
    async fn increment_if_exists_gives_up_on_a_held_lock() {
        let cache = cache().await;
        let key = test_key("locked");
        let lock_key = format!("{key}:increment_lock");
        cache.insert_with_ttl(&key, 10i64, 60).await.unwrap();
        assert!(cache.try_acquire_lock(&lock_key, 60).await.unwrap());

        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), None);
        assert_eq!(cache.get::<i64>(&key).await.unwrap(), Some(10));

        cache.release_lock(&lock_key).await.unwrap();
        cache.remove(&key).await.unwrap();
    }

    /// The lock expires on its own, so a holder that died doesn't block for long.
    #[tokio::test]
    #[ignore]
    async fn increment_if_exists_recovers_after_an_abandoned_lock() {
        let cache = cache().await;
        let key = test_key("abandoned");
        cache.insert_with_ttl(&key, 10i64, 60).await.unwrap();
        assert!(
            cache
                .try_acquire_lock(
                    &format!("{key}:increment_lock"),
                    INCREMENT_IF_EXISTS_LOCK_TTL_SECONDS
                )
                .await
                .unwrap()
        );

        tokio::time::sleep(std::time::Duration::from_millis(
            INCREMENT_IF_EXISTS_LOCK_TTL_SECONDS * 1000 + 200,
        ))
        .await;
        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), Some(15));

        cache.remove(&key).await.unwrap();
    }

    /// A key without a TTL is never a seeded counter (e.g. one INCRBY recreated
    /// after an expiry): it is dropped, not incremented forever.
    #[tokio::test]
    #[ignore]
    async fn increment_if_exists_drops_a_key_without_a_ttl() {
        let cache = cache().await;
        let key = test_key("unexpiring");
        cache.insert(&key, 10i64).await.unwrap();

        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), None);
        assert!(!cache.exists(&key).await.unwrap());
    }

    #[tokio::test]
    #[ignore]
    async fn insert_with_ttl_if_absent_never_overwrites() {
        let cache = cache().await;
        let key = test_key("seed");

        assert!(
            cache
                .insert_with_ttl_if_absent(&key, 10i64, 60)
                .await
                .unwrap()
        );
        assert_eq!(cache.increment_if_exists(&key, 5).await.unwrap(), Some(15));
        assert!(
            !cache
                .insert_with_ttl_if_absent(&key, 99i64, 600)
                .await
                .unwrap()
        );
        assert_eq!(cache.get::<i64>(&key).await.unwrap(), Some(15));
        let ttl: i64 = cache.connection.current_clone().ttl(&key).await.unwrap();
        assert!(
            (1..=60).contains(&ttl),
            "the first TTL must stay, got {ttl}"
        );

        cache.remove(&key).await.unwrap();
    }
}

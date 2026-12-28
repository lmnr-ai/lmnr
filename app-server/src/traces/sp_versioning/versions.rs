//! Version registry, per [`VersionKind`]: per-partition live versions, their
//! static line sets (cheap subset match) and the byte-identity memo.
//! `partition` is always [`VersionKind::partition`] of the text's agent.
//!
//! Split keys by access pattern: the registry is a tiny list read per
//! classification; line sets are read per live version by the cheap match. A
//! registry entry whose line-set key lapsed independently is skipped by the
//! cheap match; the next full run re-derives the hash and restores the key.
//! Both key families share `VERSION_TTL_SECONDS`, slid by `touch_version` on
//! probe hits so only versions nothing matches age out.
//!
//! The empty version ([`similarity::empty_version_hash`], a fully dynamic
//! text) stores an empty line set and is excluded from the cheap match (see
//! [`cheap_match`]).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::cache::{Cache, CacheTrait};

use super::{VersionKind, similarity};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionEntry {
    pub version_hash: String,
    pub minted_at: i64,
}

pub fn versions_cache_key(kind: VersionKind, project_id: Uuid, partition: &str) -> String {
    format!("{}:{project_id}:{partition}", kind.keys().registry)
}

pub fn version_lines_cache_key(
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    version_hash: &str,
) -> String {
    format!(
        "{}:{project_id}:{partition}:{version_hash}",
        kind.keys().version_lines
    )
}

/// Scoped by partition: the same text can be versioned in more than one (a
/// user message sent as a first turn and as a follow-up).
pub fn memo_cache_key(
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    full_prompt_hash: &str,
) -> String {
    format!(
        "{}:{project_id}:{partition}:{full_prompt_hash}",
        kind.keys().memo
    )
}

/// Per-partition mint lock. Held only across the registry RMW + mint-event
/// publish — milliseconds.
pub fn mint_lock_cache_key(kind: VersionKind, project_id: Uuid, partition: &str) -> String {
    format!("{}:{project_id}:{partition}", kind.keys().mint_lock)
}

/// Live versions, newest-minted first. Missing key ⇒ empty.
pub async fn load_registry(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
) -> anyhow::Result<Vec<VersionEntry>> {
    let key = versions_cache_key(kind, project_id, partition);
    cache
        .get::<Vec<VersionEntry>>(&key)
        .await
        .map(Option::unwrap_or_default)
        .map_err(|e| anyhow::anyhow!("Failed to read version registry {key}: {e:?}"))
}

/// A version's static line set, or `None` when the key has lapsed. An empty
/// set is the empty version's, not a lapse.
pub async fn load_version_lines(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    version_hash: &str,
) -> Option<Vec<u64>> {
    let lines_key = version_lines_cache_key(kind, project_id, partition, version_hash);
    cache.get::<Vec<u64>>(&lines_key).await.unwrap_or_default()
}

/// Largest-match-wins cheap classification: among live versions whose static
/// line set is a subset of the prompt's lines, pick the one with the most
/// lines. Checking every live version (not first-hit) matters after an
/// addition — the old, smaller set still subset-matches new prompts and a
/// first-hit scan could mislabel them. Version entries whose line-set key
/// lapsed are skipped.
///
/// The empty version is never cheap-matched: its empty set is a subset of
/// everything, so it would absorb every text no real version matches and keep
/// new templates from ever reaching the miss path that mints them. A text is
/// labeled empty only by the full algorithm, when its own cluster shares no
/// line.
pub async fn cheap_match(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    prompt_lines: &HashSet<u64>,
) -> anyhow::Result<Option<String>> {
    let registry = load_registry(cache, kind, project_id, partition).await?;
    let empty = similarity::empty_version_hash();
    let mut best: Option<(usize, String)> = None;
    for version in registry.into_iter().filter(|v| v.version_hash != empty) {
        let Some(lines) =
            load_version_lines(cache, kind, project_id, partition, &version.version_hash).await
        else {
            continue;
        };
        if similarity::is_subset(&lines, prompt_lines)
            && best.as_ref().is_none_or(|(len, _)| lines.len() > *len)
        {
            best = Some((lines.len(), version.version_hash));
        }
    }
    Ok(best.map(|(_, hash)| hash))
}

/// Slide the TTLs of a version that just resolved a prompt — the registry it
/// lives in and its line set — so a version still matching prompts never
/// expires while one nothing matched for `VERSION_TTL_SECONDS` ages out.
pub async fn touch_version(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    version_hash: &str,
) {
    let ttl = crate::env::user_template::VERSION_TTL_SECONDS.get();
    let keys = [
        versions_cache_key(kind, project_id, partition),
        version_lines_cache_key(kind, project_id, partition, version_hash),
    ];
    for key in &keys {
        if let Err(e) = cache.set_ttl(key, ttl).await {
            log::warn!("[SP_VERSIONING] Failed to refresh TTL on {key}: {e:?}");
        }
    }
}

/// (Re)write a registered version's line set. Covers the key lapsing ahead of
/// the registry entry (the registry is rewritten on every mint for the agent,
/// the line set only at its own mint), after which the cheap match would skip
/// the version forever and every prompt of that shape would take the
/// full-algorithm path. Idempotent for a given hash, so callers write
/// unconditionally. No registry RMW, so no mint lock is needed.
pub async fn restore_version_lines(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    version_hash: &str,
    static_lines: &[u64],
) {
    let ttl = crate::env::user_template::VERSION_TTL_SECONDS.get();
    let lines_key = version_lines_cache_key(kind, project_id, partition, version_hash);
    if let Err(e) = cache.insert_with_ttl(&lines_key, static_lines, ttl).await {
        log::warn!("[SP_VERSIONING] Failed to restore version lines {lines_key}: {e:?}");
    }
}

pub async fn memo_get(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    full_prompt_hash: &str,
) -> Option<String> {
    let key = memo_cache_key(kind, project_id, partition, full_prompt_hash);
    match cache.get::<String>(&key).await {
        Ok(memo) => memo,
        Err(e) => {
            log::warn!("[SP_VERSIONING] Failed to read memo {key}: {e:?}");
            None
        }
    }
}

/// Best-effort: a lost memo write only costs one re-classification.
pub async fn memo_set(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    full_prompt_hash: &str,
    version_hash: &str,
) {
    let key = memo_cache_key(kind, project_id, partition, full_prompt_hash);
    let ttl = crate::env::user_template::MEMO_TTL_SECONDS.get();
    if let Err(e) = cache
        .insert_with_ttl(&key, version_hash.to_string(), ttl)
        .await
    {
        log::warn!("[SP_VERSIONING] Failed to write memo {key}: {e:?}");
    }
}

/// Register a freshly minted version: write its line set, then prepend it to
/// the registry (RMW — callers hold the per-agent mint lock), evicting versions
/// past the cap. Write order makes the registry entry the commit point: a crash
/// before it leaves a dangling line-set key that the TTL cleans.
pub async fn register_version(
    cache: &Cache,
    kind: VersionKind,
    project_id: Uuid,
    partition: &str,
    version_hash: &str,
    static_lines: &[u64],
) -> anyhow::Result<()> {
    let ttl = crate::env::user_template::VERSION_TTL_SECONDS.get();
    let cap = crate::env::user_template::VERSION_CAP.get();

    let lines_key = version_lines_cache_key(kind, project_id, partition, version_hash);
    cache
        .insert_with_ttl(&lines_key, static_lines, ttl)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to write version lines {lines_key}: {e:?}"))?;

    let registry_key = versions_cache_key(kind, project_id, partition);
    let mut registry = load_registry(cache, kind, project_id, partition).await?;
    registry.retain(|v| v.version_hash != version_hash);
    registry.insert(
        0,
        VersionEntry {
            version_hash: version_hash.to_string(),
            minted_at: chrono::Utc::now().timestamp(),
        },
    );
    let evicted: Vec<VersionEntry> = registry.split_off(cap.min(registry.len()));
    cache
        .insert_with_ttl(&registry_key, &registry, ttl)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to write version registry {registry_key}: {e:?}"))?;

    for version in evicted {
        let key = version_lines_cache_key(kind, project_id, partition, &version.version_hash);
        if let Err(e) = cache.remove(&key).await {
            log::warn!("[SP_VERSIONING] Failed to remove evicted {key}: {e:?}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::in_memory::InMemoryCache;

    const KIND: VersionKind = VersionKind::UserTemplate;

    fn make_cache() -> Cache {
        Cache::InMemory(InMemoryCache::new(None))
    }

    fn lines_of(text: &str) -> Vec<u64> {
        similarity::line_hashes(text)
    }

    #[tokio::test]
    async fn cheap_match_picks_largest_subset() {
        let cache = make_cache();
        let project_id = Uuid::new_v4();
        let agent = "agent01";

        // Old version: smaller static set (pre-addition).
        let old_lines = lines_of("head\ntail");
        register_version(&cache, KIND, project_id, agent, "oldhash1", &old_lines)
            .await
            .unwrap();
        // New version: superset static set (post-addition).
        let new_lines = lines_of("head\nnew section\ntail");
        register_version(&cache, KIND, project_id, agent, "newhash1", &new_lines)
            .await
            .unwrap();

        // A new-version prompt matches BOTH sets; largest must win.
        let prompt = similarity::line_hash_set(&lines_of("head\nnew section\ndynamic\ntail"));
        let matched = cheap_match(&cache, KIND, project_id, agent, &prompt)
            .await
            .unwrap();
        assert_eq!(matched.as_deref(), Some("newhash1"));

        // An old-version prompt (no new section) only matches the old set.
        let prompt = similarity::line_hash_set(&lines_of("head\ndynamic\ntail"));
        let matched = cheap_match(&cache, KIND, project_id, agent, &prompt)
            .await
            .unwrap();
        assert_eq!(matched.as_deref(), Some("oldhash1"));

        // An unrelated prompt matches nothing.
        let prompt = similarity::line_hash_set(&lines_of("completely\nunrelated"));
        let matched = cheap_match(&cache, KIND, project_id, agent, &prompt)
            .await
            .unwrap();
        assert_eq!(matched, None);
    }

    /// The empty version would subset-match everything, so the cheap match
    /// never picks it: an unmatched text must reach the miss path, where its
    /// own template can be minted.
    #[tokio::test]
    async fn empty_version_is_never_cheap_matched() {
        let cache = make_cache();
        let project_id = Uuid::new_v4();
        let agent = "agent01";
        let empty = similarity::empty_version_hash();

        register_version(&cache, KIND, project_id, agent, &empty, &[])
            .await
            .unwrap();
        register_version(
            &cache,
            KIND,
            project_id,
            agent,
            "realhash",
            &lines_of("head\ntail"),
        )
        .await
        .unwrap();

        let scaffolded = similarity::line_hash_set(&lines_of("head\ndynamic\ntail"));
        let matched = cheap_match(&cache, KIND, project_id, agent, &scaffolded)
            .await
            .unwrap();
        assert_eq!(matched.as_deref(), Some("realhash"));

        let bare = similarity::line_hash_set(&lines_of("just a task"));
        let matched = cheap_match(&cache, KIND, project_id, agent, &bare)
            .await
            .unwrap();
        assert_eq!(matched, None);
        assert_eq!(
            load_version_lines(&cache, KIND, project_id, agent, &empty).await,
            Some(Vec::new()),
            "an empty line set is a real version, not a lapsed key"
        );
    }

    #[tokio::test]
    async fn register_version_caps_registry_and_evicts_keys() {
        let cache = make_cache();
        let project_id = Uuid::new_v4();
        let agent = "agent01";
        let cap = crate::env::user_template::VERSION_CAP.get();

        for i in 0..cap + 2 {
            let lines = lines_of(&format!("static {i}"));
            register_version(&cache, KIND, project_id, agent, &format!("hash{i}"), &lines)
                .await
                .unwrap();
        }

        let registry = load_registry(&cache, KIND, project_id, agent)
            .await
            .unwrap();
        assert_eq!(registry.len(), cap);
        assert_eq!(registry[0].version_hash, format!("hash{}", cap + 1));

        // Evicted versions' side keys are gone.
        let evicted_lines = version_lines_cache_key(KIND, project_id, agent, "hash0");
        assert!(!cache.exists(&evicted_lines).await.unwrap());
    }

    #[tokio::test]
    async fn memo_roundtrip() {
        let cache = make_cache();
        let project_id = Uuid::new_v4();
        assert_eq!(
            memo_get(&cache, KIND, project_id, "agent01", "fph").await,
            None
        );
        memo_set(&cache, KIND, project_id, "agent01", "fph", "vhash").await;
        assert_eq!(
            memo_get(&cache, KIND, project_id, "agent01", "fph")
                .await
                .as_deref(),
            Some("vhash")
        );
        assert_eq!(
            memo_get(&cache, KIND, project_id, "agent02", "fph").await,
            None,
            "partitions never read each other's memo"
        );
    }
}

//! `trace_first_inputs`: the earliest LLM span of each conversation in a trace.
//!
//! A conversation is keyed by [`scope_key`]: the span's `prompt_hash` (or its
//! first message hash when it has none) plus its first non-system message
//! hash. A dynamic system prompt still maps to one `prompt_hash`, and the first
//! user message separates conversations that share a prompt. A harness that
//! starts a fresh conversation on every call gets one row per call, which is
//! correct.
//!
//! The earliest span wins in three places: within a batch ([`earliest`]),
//! across batches through a Redis claim that skips later writes
//! ([`claim`]), and in ClickHouse through `ver` when both of those miss.

use std::collections::{HashMap, hash_map::Entry};

use serde_json::Value;
use uuid::Uuid;

use crate::{
    cache::{Cache, CacheTrait, LockClaim, keys::TRACE_FIRST_INPUT_CACHE_KEY},
    ch::trace_first_inputs::CHTraceFirstInput,
    db::spans::Span,
    traces::{dedup::ContentHash, span_attributes::SPAN_PROMPT_HASH},
};

/// Outlives the arrival spread of one trace's batches (p99: well under an
/// hour); a later span arriving after expiry only writes a row `ver` discards.
const CLAIM_TTL_SECONDS: u64 = 6 * 3600;

/// Conversation key of an LLM span's input. `None` for an empty input.
pub fn scope_key(
    prompt_hash: Option<&str>,
    messages: &[Value],
    hashes: &[ContentHash],
) -> Option<ContentHash> {
    let first = hashes.first()?;
    let prompt = match prompt_hash {
        Some(prompt_hash) if !prompt_hash.is_empty() => prompt_hash.to_string(),
        _ => hex::encode(first),
    };
    let first_non_system = messages
        .iter()
        .zip(hashes)
        .find(|(message, _)| message.get("role").and_then(Value::as_str) != Some("system"))
        .map(|(_, hash)| *hash)
        .unwrap_or_default();

    let mut hasher = blake3::Hasher::new();
    hasher.update(prompt.as_bytes());
    hasher.update(&[0]);
    hasher.update(&first_non_system);
    Some(*hasher.finalize().as_bytes())
}

/// [`scope_key`] of an LLM span whose input verdict has `hashes`, read off
/// the span before the producer strips its input.
pub fn input_scope_key(span: &Span, hashes: &[ContentHash]) -> Option<ContentHash> {
    let Some(Value::Array(messages)) = span.input.as_ref() else {
        return None;
    };
    let prompt_hash = span
        .attributes
        .raw_attributes
        .get(SPAN_PROMPT_HASH)
        .and_then(Value::as_str);
    scope_key(prompt_hash, messages, hashes)
}

#[derive(Debug, Clone, PartialEq)]
pub struct FirstInputCandidate {
    pub project_id: Uuid,
    pub trace_id: Uuid,
    pub scope_key: ContentHash,
    pub span_id: Uuid,
    pub start_time_ns: i64,
}

#[derive(PartialEq, Eq, Hash)]
struct ConversationKey {
    project_id: Uuid,
    trace_id: Uuid,
    scope_key: ContentHash,
}

/// The earliest candidate per conversation; ties go to the smaller span id so
/// a redelivered batch picks the same span.
pub fn earliest(candidates: Vec<FirstInputCandidate>) -> Vec<FirstInputCandidate> {
    let mut winners: HashMap<ConversationKey, FirstInputCandidate> = HashMap::new();
    for candidate in candidates {
        let key = ConversationKey {
            project_id: candidate.project_id,
            trace_id: candidate.trace_id,
            scope_key: candidate.scope_key,
        };
        match winners.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(candidate);
            }
            Entry::Occupied(mut slot) => {
                let current = slot.get();
                if (candidate.start_time_ns, candidate.span_id)
                    < (current.start_time_ns, current.span_id)
                {
                    slot.insert(candidate);
                }
            }
        }
    }
    winners.into_values().collect()
}

fn claim_key(candidate: &FirstInputCandidate) -> String {
    format!(
        "{TRACE_FIRST_INPUT_CACHE_KEY}:{}:{}:{}",
        candidate.project_id,
        candidate.trace_id,
        hex::encode(candidate.scope_key)
    )
}

fn start_micros(start_time_ns: i64) -> i64 {
    start_time_ns.max(0) / 1000
}

/// First-input rows to insert and the `tfi:` keys this batch holds for them.
#[derive(Default)]
pub struct Claims {
    pub rows: Vec<CHTraceFirstInput>,
    keys: Vec<String>,
}

impl Claims {
    /// Drops the batch's claims when its rows did not land, so a later span of
    /// the conversation is not skipped until the TTL. A retry claims again.
    pub async fn release(&self, cache: &Cache) {
        for key in &self.keys {
            let _ = cache.remove(key).await;
        }
    }
}

/// Rows for the candidates no earlier span has claimed. One `SET NX GET`
/// per candidate; only a candidate earlier than the stored claim (batches
/// arriving out of order) pays a second write to lower it. That overwrite is
/// not atomic, but losing a race only costs a row `ver` discards. A Redis error
/// writes the row anyway: `ver` decides on merge and readers take the minimum.
pub async fn claim(cache: &Cache, candidates: Vec<FirstInputCandidate>) -> Claims {
    let mut claims = Claims::default();
    for candidate in candidates {
        let start_us = start_micros(candidate.start_time_ns);
        let key = claim_key(&candidate);
        let claimed = cache
            .try_acquire_lock_with_owner(&key, &start_us.to_string(), CLAIM_TTL_SECONDS)
            .await;
        let acquired = matches!(claimed, Ok(LockClaim::Acquired));
        let held = match claimed {
            Ok(LockClaim::Held(Some(owner))) => owner.parse::<i64>().ok(),
            Ok(LockClaim::Acquired | LockClaim::Held(None)) | Err(_) => None,
        };
        match held {
            // A retry of the claiming batch compares equal and writes again.
            Some(held) if held < start_us => continue,
            Some(held) if held > start_us => {
                let _ = cache
                    .insert_with_ttl(&key, start_us.to_string(), CLAIM_TTL_SECONDS)
                    .await;
            }
            _ => {}
        }
        if acquired || held.is_some() {
            claims.keys.push(key);
        }
        claims.rows.push(CHTraceFirstInput {
            project_id: candidate.project_id,
            trace_id: candidate.trace_id,
            scope_key: candidate.scope_key,
            span_id: candidate.span_id,
            start_time: candidate.start_time_ns,
            ver: u64::MAX - start_us as u64,
        });
    }
    claims
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::{cache::in_memory::InMemoryCache, traces::dedup::content_hash};

    fn hashes(messages: &[Value]) -> Vec<ContentHash> {
        messages.iter().map(content_hash).collect()
    }

    #[test]
    fn calls_of_one_conversation_share_a_key() {
        let first = vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "hi"}),
        ];
        let mut later = first.clone();
        later.push(json!({"role": "assistant", "content": "hello"}));
        later.push(json!({"role": "user", "content": "more"}));
        assert_eq!(
            scope_key(Some("p"), &first, &hashes(&first)),
            scope_key(Some("p"), &later, &hashes(&later))
        );
    }

    #[test]
    fn a_new_first_user_message_is_a_new_conversation() {
        let a = vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "task a"}),
        ];
        let b = vec![
            json!({"role": "system", "content": "be brief"}),
            json!({"role": "user", "content": "task b"}),
        ];
        assert_ne!(
            scope_key(Some("p"), &a, &hashes(&a)),
            scope_key(Some("p"), &b, &hashes(&b))
        );
    }

    #[test]
    fn a_dynamic_system_prompt_keeps_the_key_through_its_prompt_hash() {
        let a = vec![
            json!({"role": "system", "content": "time is 10:00"}),
            json!({"role": "user", "content": "hi"}),
        ];
        let b = vec![
            json!({"role": "system", "content": "time is 10:05"}),
            json!({"role": "user", "content": "hi"}),
        ];
        assert_eq!(
            scope_key(Some("p"), &a, &hashes(&a)),
            scope_key(Some("p"), &b, &hashes(&b))
        );
        assert_ne!(
            scope_key(None, &a, &hashes(&a)),
            scope_key(None, &b, &hashes(&b)),
            "without a prompt hash the first message stands in for it"
        );
    }

    fn candidate(trace_id: Uuid, span_id: Uuid, start_time_ns: i64) -> FirstInputCandidate {
        FirstInputCandidate {
            project_id: Uuid::nil(),
            trace_id,
            scope_key: [1; 32],
            span_id,
            start_time_ns,
        }
    }

    #[test]
    fn earliest_keeps_one_span_per_conversation() {
        let trace_id = Uuid::new_v4();
        let early = candidate(trace_id, Uuid::new_v4(), 10);
        let late = candidate(trace_id, Uuid::new_v4(), 20);
        let other_trace = candidate(Uuid::new_v4(), Uuid::new_v4(), 30);
        let mut winners = earliest(vec![late, early.clone(), other_trace.clone()]);
        winners.sort_by_key(|c| c.start_time_ns);
        assert_eq!(winners, vec![early, other_trace]);
    }

    #[tokio::test]
    async fn a_later_batch_does_not_write_over_an_earlier_span() {
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        let trace_id = Uuid::new_v4();
        let early = candidate(trace_id, Uuid::new_v4(), 10_000);
        let rows = claim(&cache, vec![early.clone()]).await.rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ver, u64::MAX - 10);

        let late = candidate(trace_id, Uuid::new_v4(), 20_000);
        assert!(claim(&cache, vec![late]).await.rows.is_empty());
        assert_eq!(
            claim(&cache, vec![early]).await.rows.len(),
            1,
            "a retry writes again"
        );
    }

    #[tokio::test]
    async fn an_earlier_span_in_a_later_batch_lowers_the_claim() {
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        let trace_id = Uuid::new_v4();
        let late = candidate(trace_id, Uuid::new_v4(), 20_000);
        assert_eq!(claim(&cache, vec![late.clone()]).await.rows.len(), 1);

        let early = candidate(trace_id, Uuid::new_v4(), 10_000);
        let rows = claim(&cache, vec![early]).await.rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ver, u64::MAX - 10);
        assert!(
            claim(&cache, vec![late]).await.rows.is_empty(),
            "the earlier span now holds the claim"
        );
    }

    #[tokio::test]
    async fn a_released_claim_lets_a_later_span_write() {
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        let trace_id = Uuid::new_v4();
        let early = candidate(trace_id, Uuid::new_v4(), 10_000);
        claim(&cache, vec![early]).await.release(&cache).await;

        let late = candidate(trace_id, Uuid::new_v4(), 20_000);
        assert_eq!(claim(&cache, vec![late.clone()]).await.rows.len(), 1);

        let skipped = claim(&cache, vec![candidate(trace_id, Uuid::new_v4(), 30_000)]).await;
        skipped.release(&cache).await;
        assert!(
            claim(&cache, vec![candidate(trace_id, Uuid::new_v4(), 40_000)])
                .await
                .rows
                .is_empty(),
            "a batch that skipped never releases the holder's claim"
        );
    }
}

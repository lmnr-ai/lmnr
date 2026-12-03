//! Per-message dedup of an LLM span's `input` / `output` arrays.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    ContentHash, ContentOwner, SeenMarks, SharedContentBatch, content_hash, content_owner, is_seen,
    span_group_id, storage_seen_key, trace_new_key,
};
use crate::{
    cache::Cache,
    ch::trace_tables,
    db::spans::Span,
    traces::prompt_hash::message_role,
    utils::{estimate_json_size, sanitize_string},
};

/// Producer's verdict for one message array, on two independent axes.
/// `trace_new_indices` are the positions this trace hasn't seen yet (search);
/// `storage_miss_indices` are the positions absent from `unique_content`
/// under the span's group (insert). Neither implies the other: the group can
/// change mid-trace (late session adopt, expired hint), so a trace-seen hash
/// may still be missing under the current group. `contents` carries the JSON
/// for every position in either list; everything else rides as hashes only.
/// `size_bytes` is the whole array's raw JSON size: the producer strips the
/// field off the span, so this is all the consumer has for
/// `original_size_bytes`.
///
/// The `owner_*` / `foreign_owners` fields are filled only while
/// the per-trace tables are written (`crate::ch::trace_tables`); `contents` then
/// also covers every owner-miss position.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct MessageDedup {
    pub hashes: Vec<ContentHash>,
    #[serde(default)]
    pub trace_new_indices: Vec<u16>,
    #[serde(default)]
    pub storage_miss_indices: Vec<u16>,
    #[serde(default)]
    pub contents: BTreeMap<u16, String>,
    #[serde(default)]
    pub size_bytes: usize,
    /// Positions with no `trace_content` row under the span's group: written
    /// as rows owned by this trace.
    #[serde(default)]
    pub owner_miss_indices: Vec<u16>,
    /// Positions whose row an earlier trace of the session owns.
    #[serde(default)]
    pub foreign_owners: BTreeMap<u16, Uuid>,
    /// `crate::traces::prompt_hash::Role` of each message, aligned 1:1 with
    /// `hashes`. Empty from producers that predate it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<i8>,
    /// The producer ran the `co:` axis. Without it the owner fields are empty,
    /// and the span stays out of the per-trace tables.
    #[serde(default)]
    pub owners_checked: bool,
}

/// Producer-side: hash each message and consult both Redis axes. `None` when
/// the span isn't an LLM span or `value` isn't a non-empty array — an empty
/// `Some([])` keeps its wire shape so `CHSpan.input/output` round-trips as `[]`.
pub async fn build_message_dedup(
    span: &Span,
    value: Option<&Value>,
    cache: &Cache,
) -> Option<MessageDedup> {
    // The `co:` axis, only while the per-trace tables are written.
    let track_owners = trace_tables::writes_enabled();
    if !span.is_llm_span() {
        return None;
    }
    let items = match value? {
        Value::Array(items) if !items.is_empty() => items,
        _ => return None,
    };
    let group_id = span_group_id(span);

    let mut hashes: Vec<ContentHash> = Vec::with_capacity(items.len());
    let mut roles: Vec<i8> = Vec::with_capacity(items.len());
    let mut trace_new_indices: Vec<u16> = Vec::new();
    let mut storage_miss_indices: Vec<u16> = Vec::new();
    let mut contents: BTreeMap<u16, String> = BTreeMap::new();
    let mut owner_miss_indices: Vec<u16> = Vec::new();
    let mut foreign_owners: BTreeMap<u16, Uuid> = BTreeMap::new();
    let mut seen_in_span: HashSet<ContentHash> = HashSet::new();

    for (idx, item) in items.iter().enumerate() {
        let hash = content_hash(item);
        hashes.push(hash);
        // Before the `continue`s below, which still keep the hash.
        roles.push(message_role(item) as i8);
        let Ok(pos) = u16::try_from(idx) else {
            continue;
        };
        if !seen_in_span.insert(hash) {
            continue;
        }

        // Both axes for every message: the span's group may differ from the
        // one an earlier span in this trace stored the hash under.
        let trace_key = trace_new_key(span.project_id, span.trace_id, &hash);
        let storage_key = storage_seen_key(span.project_id, &group_id, &hash);
        let owner_lookup = async {
            if track_owners {
                content_owner(cache, span.project_id, &group_id, span.trace_id, &hash).await
            } else {
                ContentOwner::ThisTrace
            }
        };
        let (trace_seen, storage_seen, owner) = tokio::join!(
            is_seen(cache, &trace_key),
            is_seen(cache, &storage_key),
            owner_lookup
        );
        if !trace_seen {
            trace_new_indices.push(pos);
        }
        if !storage_seen {
            storage_miss_indices.push(pos);
        }
        let owner_miss = match owner {
            ContentOwner::Unknown => {
                owner_miss_indices.push(pos);
                true
            }
            ContentOwner::ThisTrace => false,
            ContentOwner::Earlier(owner) => {
                foreign_owners.insert(pos, owner);
                false
            }
        };
        if !trace_seen || !storage_seen || owner_miss {
            // Ingest-order JSON (serde `preserve_order`) so reads reconstruct
            // byte-identical to the non-dedup path; only the hash is canonical.
            contents.insert(pos, sanitize_string(&item.to_string()));
        }
    }

    Some(MessageDedup {
        hashes,
        trace_new_indices,
        storage_miss_indices,
        contents,
        size_bytes: items.iter().map(estimate_json_size).sum(),
        owner_miss_indices,
        foreign_owners,
        roles,
        owners_checked: track_owners,
    })
}

/// Consumer-side resolution of one field's verdicts across a batch, every
/// `Vec` aligned with the spans slice it was built from. `span_content_bytes`
/// is what each span newly added to the shared batch (a hash shared within the
/// flush bills its first referrer only). `span_trace_new_contents` is aligned
/// with `span_new_indices` and feeds Quickwit; positions that are also
/// storage-miss duplicate the shared row — the PII redactor rewrites both.
pub struct MessageBatch {
    pub span_hashes: Vec<Vec<ContentHash>>,
    /// Empty unless the verdict's roles align with its hashes.
    pub span_roles: Vec<Vec<i8>>,
    pub span_content_bytes: Vec<usize>,
    pub span_new_indices: Vec<Vec<u16>>,
    pub span_trace_new_contents: Vec<Vec<String>>,
}

impl MessageBatch {
    /// Spans without a verdict (non-LLM, non-array field, legacy producer)
    /// resolve to empty hashes, the same fall-through as the non-dedup path.
    pub fn build(
        spans: &[&Span],
        dedups: &[Option<MessageDedup>],
        shared: &mut SharedContentBatch,
    ) -> Self {
        debug_assert_eq!(spans.len(), dedups.len());
        let mut batch = MessageBatch {
            span_hashes: Vec::with_capacity(spans.len()),
            span_roles: Vec::with_capacity(spans.len()),
            span_content_bytes: Vec::with_capacity(spans.len()),
            span_new_indices: Vec::with_capacity(spans.len()),
            span_trace_new_contents: Vec::with_capacity(spans.len()),
        };

        for (span, dedup) in spans.iter().zip(dedups) {
            let Some(dedup) = dedup else {
                batch.push_empty();
                continue;
            };
            let group_id = span_group_id(span);

            // Bounds-checked: a malformed wire verdict skips its bad entries
            // instead of panicking and requeueing the whole flush forever.
            let mut content_bytes = 0;
            for &pos in &dedup.storage_miss_indices {
                let (Some(&hash), Some(content)) =
                    (dedup.hashes.get(pos as usize), dedup.contents.get(&pos))
                else {
                    continue;
                };
                content_bytes += shared.insert(span.project_id, &group_id, hash, content);
            }

            let mut new_indices = Vec::with_capacity(dedup.trace_new_indices.len());
            let mut trace_new_contents = Vec::with_capacity(dedup.trace_new_indices.len());
            for &pos in &dedup.trace_new_indices {
                let Some(content) = dedup.contents.get(&pos) else {
                    continue;
                };
                new_indices.push(pos);
                trace_new_contents.push(content.clone());
            }

            batch.span_hashes.push(dedup.hashes.clone());
            batch
                .span_roles
                .push(if dedup.roles.len() == dedup.hashes.len() {
                    dedup.roles.clone()
                } else {
                    Vec::new()
                });
            batch.span_content_bytes.push(content_bytes);
            batch.span_new_indices.push(new_indices);
            batch.span_trace_new_contents.push(trace_new_contents);
        }
        batch
    }

    fn push_empty(&mut self) {
        self.span_hashes.push(Vec::new());
        self.span_roles.push(Vec::new());
        self.span_content_bytes.push(0);
        self.span_new_indices.push(Vec::new());
        self.span_trace_new_contents.push(Vec::new());
    }

    /// Trace-new marks for every position this batch recorded as a first
    /// occurrence, storage hit or not. `skip(i)` leaves batch entry `i`
    /// unstamped so its messages are trace-new again on the next span.
    pub fn trace_new_marks(
        &self,
        spans: &[&Span],
        marks: &mut SeenMarks,
        skip: impl Fn(usize) -> bool,
    ) {
        for (i, ((span, hashes), positions)) in spans
            .iter()
            .zip(&self.span_hashes)
            .zip(&self.span_new_indices)
            .enumerate()
        {
            if skip(i) {
                continue;
            }
            for &pos in positions {
                if let Some(hash) = hashes.get(pos as usize) {
                    marks.trace_new(span.project_id, span.trace_id, hash);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use uuid::Uuid;

    use super::*;
    use crate::{
        cache::{CacheTrait, in_memory::InMemoryCache},
        db::spans::SpanType,
    };

    const SESSION_ATTR: &str = "lmnr.association.properties.session_id";

    fn make_cache() -> Arc<Cache> {
        Arc::new(Cache::InMemory(InMemoryCache::new(None)))
    }

    fn llm_span(project_id: Uuid, trace_id: Uuid, input: Value) -> Span {
        Span {
            span_type: SpanType::LLM,
            project_id,
            trace_id,
            input: Some(input),
            ..Default::default()
        }
    }

    fn session_span(project_id: Uuid, trace_id: Uuid, session: &str, input: Value) -> Span {
        let mut span = llm_span(project_id, trace_id, input);
        span.attributes
            .raw_attributes
            .insert(SESSION_ATTR.to_string(), json!(session));
        span
    }

    async fn mark_seen(cache: &Cache, key: &str) {
        cache.insert_with_ttl(key, "1", 60).await.unwrap();
    }

    #[test]
    fn wire_shape_roundtrips_and_missing_fields_default() {
        let dedup = MessageDedup {
            hashes: vec![[0u8; 32]],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![],
            contents: BTreeMap::from([(0, "{}".to_string())]),
            size_bytes: 4,
            ..Default::default()
        };
        let back: MessageDedup =
            serde_json::from_str(&serde_json::to_string(&dedup).unwrap()).unwrap();
        assert_eq!(back.trace_new_indices, vec![0]);
        assert_eq!(back.storage_miss_indices, Vec::<u16>::new());
        assert_eq!(back.contents.get(&0).map(String::as_str), Some("{}"));

        let zero_hash = format!("[{}]", vec!["0"; 32].join(","));
        let minimal: MessageDedup =
            serde_json::from_str(&format!(r#"{{"hashes":[{zero_hash}]}}"#)).unwrap();
        assert!(minimal.trace_new_indices.is_empty());
        assert!(minimal.storage_miss_indices.is_empty());
        assert!(minimal.contents.is_empty());
    }

    #[tokio::test]
    async fn returns_none_for_empty_input_array() {
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([]));
        assert!(
            build_message_dedup(&span, span.input.as_ref(), &make_cache())
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn roles_stay_aligned_with_hashes_when_a_message_repeats() {
        let tool_result = json!({"role": "tool", "content": "same"});
        let span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([
                {"role": "system", "content": "s"},
                {"role": "user", "content": "u"},
                {"type": "function_call", "name": "f"},
                tool_result,
                {"type": "function_call", "name": "f"},
                tool_result,
            ]),
        );
        let dedup = build_message_dedup(&span, span.input.as_ref(), &make_cache())
            .await
            .unwrap();
        assert_eq!(dedup.hashes.len(), 6);
        assert_eq!(dedup.roles, vec![1, 2, 3, 4, 3, 4]);
    }

    #[tokio::test]
    async fn unaligned_or_missing_roles_are_written_empty() {
        let span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([{"role": "system", "content": "s"}, {"role": "user", "content": "u"}]),
        );
        let dedup = build_message_dedup(&span, span.input.as_ref(), &make_cache())
            .await
            .unwrap();
        let older_producer = MessageDedup {
            roles: Vec::new(),
            ..dedup.clone()
        };
        let unaligned = MessageDedup {
            roles: vec![1],
            ..dedup.clone()
        };
        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(
            &[&span, &span, &span],
            &[Some(dedup), Some(older_producer), Some(unaligned)],
            &mut shared,
        );
        assert_eq!(batch.span_roles, vec![vec![1, 2], vec![], vec![]]);
    }

    #[tokio::test]
    async fn first_occurrence_is_trace_new_and_storage_miss() {
        let span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([{"role": "user", "content": "hi"}]),
        );
        let dedup = build_message_dedup(&span, span.input.as_ref(), &make_cache())
            .await
            .unwrap();
        assert_eq!(dedup.hashes.len(), 1);
        assert_eq!(dedup.trace_new_indices, vec![0]);
        assert_eq!(dedup.storage_miss_indices, vec![0]);
        assert_eq!(dedup.contents.len(), 1);
    }

    #[tokio::test]
    async fn storage_hit_in_same_group_still_ships_content_for_new_trace() {
        // Two traces in one session share the group: the second trace is a
        // storage hit (no insert) but trace-new (content travels for Quickwit).
        let project_id = Uuid::new_v4();
        let cache = make_cache();
        let msg = json!({"role": "user", "content": "hi"});
        let hash = content_hash(&msg);
        mark_seen(&cache, &storage_seen_key(project_id, "sess", &hash)).await;

        let span = session_span(project_id, Uuid::new_v4(), "sess", json!([msg]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert_eq!(dedup.trace_new_indices, vec![0]);
        assert!(dedup.storage_miss_indices.is_empty());
        assert_eq!(dedup.contents.len(), 1);
    }

    #[tokio::test]
    async fn storage_key_is_scoped_by_group() {
        // The same content stamped under another group is a miss here — the
        // read side looks it up under this span's group.
        let project_id = Uuid::new_v4();
        let cache = make_cache();
        let msg = json!({"role": "user", "content": "hi"});
        let hash = content_hash(&msg);
        mark_seen(&cache, &storage_seen_key(project_id, "other", &hash)).await;

        let span = llm_span(project_id, Uuid::new_v4(), json!([msg]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert_eq!(dedup.storage_miss_indices, vec![0]);
    }

    #[tokio::test]
    async fn seen_on_both_axes_ships_hashes_only() {
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let cache = make_cache();
        let msg = json!({"role": "user", "content": "hi"});
        let hash = content_hash(&msg);
        mark_seen(&cache, &trace_new_key(project_id, trace_id, &hash)).await;
        mark_seen(
            &cache,
            &storage_seen_key(project_id, &trace_id.to_string(), &hash),
        )
        .await;

        let span = llm_span(project_id, trace_id, json!([msg.clone(), msg]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert_eq!(dedup.hashes.len(), 2);
        assert!(dedup.trace_new_indices.is_empty());
        assert!(dedup.storage_miss_indices.is_empty());
        assert!(dedup.contents.is_empty());
    }

    #[tokio::test]
    async fn trace_seen_hash_is_storage_miss_after_group_change() {
        // Span A (no session) stored the hash under the trace group. Span C
        // adopts a session later in the same trace: trace-seen, yet the
        // session group has no row — the content must ship and be inserted,
        // or `spans_v0` reconstructs the position as `null`.
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let cache = make_cache();
        let msg = json!({"role": "user", "content": "hi"});
        let hash = content_hash(&msg);
        mark_seen(&cache, &trace_new_key(project_id, trace_id, &hash)).await;
        mark_seen(
            &cache,
            &storage_seen_key(project_id, &trace_id.to_string(), &hash),
        )
        .await;

        let span = session_span(project_id, trace_id, "sess", json!([msg]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert!(dedup.trace_new_indices.is_empty());
        assert_eq!(dedup.storage_miss_indices, vec![0]);
        assert!(dedup.contents[&0].contains("\"hi\""));

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], &mut shared);
        assert_eq!(shared.len(), 1);
        assert_eq!(shared.rows()[0].group_id, "sess");
        assert!(batch.span_content_bytes[0] > 0);
        assert!(
            batch.span_new_indices[0].is_empty(),
            "not a first occurrence"
        );
        assert!(batch.span_trace_new_contents[0].is_empty());
    }

    #[tokio::test]
    async fn batch_keeps_storage_hit_content_for_quickwit_and_marks_trace_new() {
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let cache = make_cache();
        let msg = json!({"role": "system", "content": "you are helpful"});
        let hash = content_hash(&msg);
        mark_seen(
            &cache,
            &storage_seen_key(project_id, &trace_id.to_string(), &hash),
        )
        .await;

        let span = llm_span(project_id, trace_id, json!([msg]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], &mut shared);
        assert!(shared.is_empty(), "storage hit — nothing to insert");
        assert_eq!(batch.span_content_bytes, vec![0]);
        assert_eq!(batch.span_new_indices[0], vec![0]);
        assert!(batch.span_trace_new_contents[0][0].contains("you are helpful"));

        let mut marks = SeenMarks::default();
        batch.trace_new_marks(&[&span], &mut marks, |_| false);
        assert!(!marks.is_empty());

        let mut skipped = SeenMarks::default();
        batch.trace_new_marks(&[&span], &mut skipped, |_| true);
        assert!(skipped.is_empty(), "a skipped entry stamps nothing");
    }

    #[tokio::test]
    async fn owner_axis_is_off_without_trace_tables() {
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg_hi()]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &make_cache())
            .await
            .unwrap();
        assert!(dedup.owner_miss_indices.is_empty());
        assert!(dedup.foreign_owners.is_empty());
    }

    fn msg_hi() -> Value {
        json!({"role": "user", "content": "hi"})
    }

    async fn stamp_owner(cache: &Cache, span: &Span, hash: &ContentHash, owner: Uuid) {
        let key =
            crate::traces::dedup::content_owner_key(span.project_id, &span_group_id(span), hash);
        cache
            .insert_with_ttl(&key, owner.to_string(), 60)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn owner_miss_ships_content_even_on_a_storage_hit() {
        crate::ch::trace_tables::force_writes_in_this_thread(true);
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let cache = make_cache();
        let hash = content_hash(&msg_hi());
        mark_seen(&cache, &trace_new_key(project_id, trace_id, &hash)).await;
        mark_seen(
            &cache,
            &storage_seen_key(project_id, &trace_id.to_string(), &hash),
        )
        .await;

        let span = llm_span(project_id, trace_id, json!([msg_hi()]));
        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert!(dedup.trace_new_indices.is_empty());
        assert!(dedup.storage_miss_indices.is_empty());
        assert_eq!(dedup.owner_miss_indices, vec![0]);
        assert!(dedup.contents[&0].contains("\"hi\""));

        // Shipped for `trace_content` only: no `unique_content` row.
        let mut shared = SharedContentBatch::default();
        MessageBatch::build(&[&span], &[Some(dedup)], &mut shared);
        assert!(shared.is_empty());
    }

    #[tokio::test]
    async fn content_owned_by_this_trace_rides_as_a_hash() {
        crate::ch::trace_tables::force_writes_in_this_thread(true);
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let cache = make_cache();
        let span = llm_span(project_id, trace_id, json!([msg_hi()]));
        let hash = content_hash(&msg_hi());
        mark_seen(&cache, &trace_new_key(project_id, trace_id, &hash)).await;
        mark_seen(
            &cache,
            &storage_seen_key(project_id, &trace_id.to_string(), &hash),
        )
        .await;
        stamp_owner(&cache, &span, &hash, trace_id).await;

        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert!(dedup.owner_miss_indices.is_empty());
        assert!(dedup.foreign_owners.is_empty());
        assert!(dedup.contents.is_empty());
    }

    #[tokio::test]
    async fn content_owned_by_an_earlier_session_trace_is_a_foreign_ref() {
        crate::ch::trace_tables::force_writes_in_this_thread(true);
        let project_id = Uuid::new_v4();
        let earlier = Uuid::new_v4();
        let cache = make_cache();
        let span = session_span(project_id, Uuid::new_v4(), "sess", json!([msg_hi()]));
        let hash = content_hash(&msg_hi());
        stamp_owner(&cache, &span, &hash, earlier).await;

        let dedup = build_message_dedup(&span, span.input.as_ref(), &cache)
            .await
            .unwrap();
        assert!(dedup.owner_miss_indices.is_empty());
        assert_eq!(dedup.foreign_owners.get(&0), Some(&earlier));
    }

    #[test]
    fn batch_inserts_storage_miss_under_span_group_once() {
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let msg = json!({"role": "user", "content": "hi"});
        let dedup = MessageDedup {
            hashes: vec![content_hash(&msg)],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![0],
            contents: BTreeMap::from([(0, msg.to_string())]),
            size_bytes: 0,
            ..Default::default()
        };
        let a = llm_span(project_id, trace_id, json!([msg]));
        let b = a.clone();

        let mut shared = SharedContentBatch::default();
        let batch =
            MessageBatch::build(&[&a, &b], &[Some(dedup.clone()), Some(dedup)], &mut shared);
        assert_eq!(shared.len(), 1);
        assert_eq!(shared.rows()[0].group_id, trace_id.to_string());
        assert!(batch.span_content_bytes[0] > 0);
        assert_eq!(batch.span_content_bytes[1], 0);
    }

    #[test]
    fn batch_skips_positions_without_content() {
        // A verdict that lists a position but ships no JSON for it is dropped
        // from both axes rather than misaligning Quickwit contents.
        let msg = json!({"role": "user", "content": "hi"});
        let dedup = MessageDedup {
            hashes: vec![content_hash(&msg)],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![0],
            contents: BTreeMap::new(),
            size_bytes: 0,
            ..Default::default()
        };
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg]));

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], &mut shared);
        assert!(shared.is_empty());
        assert_eq!(batch.span_hashes[0].len(), 1);
        assert!(batch.span_new_indices[0].is_empty());
        assert!(batch.span_trace_new_contents[0].is_empty());
    }
}

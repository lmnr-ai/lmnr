//! Structural dedup of LLM span payloads — input messages, output messages,
//! tool definitions — into the content-addressed `unique_content` table.
//!
//! Every blob is BLAKE3-hashed over canonical JSON and stored once per
//! `(project_id, group_id, content_hash)`. The group is the span's session when
//! it has one, else its trace ([`group_id`]): leading the key with it keeps one
//! conversation's content in one contiguous key range, so reconstructing a
//! trace reads a few granules instead of one per message.
//!
//! Two independent Redis axes gate the work:
//! - storage `s2:{project}:{group}:{hash}` — content is already in ClickHouse;
//!   skip the wire bytes and the insert.
//! - trace-new `tn:{project}:{trace}:{hash}` — first occurrence in the trace;
//!   drives `*_new_message_indices` for search and Quickwit indexing.
//!
//! The producer only reads these; the consumer stamps them ([`SeenMarks`]) once
//! the `unique_content` and `spans` inserts are both durable. The one
//! producer-side write is the trace→session hint in [`session`].
//!
//! A key is stamped some time after the producer looked for it, so two more
//! steps cover the gap: within one queue message only the first span carries a
//! given content ([`SeenLookup`]), and the consumer looks again right before
//! its flush ([`recheck`]).

mod ai_sdk_turn;
pub mod messages;
pub mod recheck;
pub mod session;
pub mod shared;
pub mod tool_normalize;
pub mod tools;

use std::{collections::HashMap, sync::LazyLock};

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    cache::{
        Cache, CacheTrait,
        keys::{DEDUP_STORAGE_SEEN_CACHE_KEY, DEDUP_TRACE_NEW_CACHE_KEY},
    },
    ch::{
        trajectory_content::CHTrajectoryContent, unique_content::CHUniqueContent,
        utils::chrono_to_nanoseconds,
    },
    db::spans::Span,
    env,
};

pub type ContentHash = [u8; 32];

static STORAGE_SEEN_TTL_SECONDS: LazyLock<u64> =
    LazyLock::new(|| env::dedup::STORAGE_SEEN_TTL_SECONDS.get());
static TRACE_NEW_TTL_SECONDS: LazyLock<u64> =
    LazyLock::new(|| env::dedup::TRACE_NEW_TTL_SECONDS.get());
const STAMP_BATCH_SIZE: usize = 1000;

/// Locality group of a span's deduped content. Mirrors the view-side
/// `if(session_id != '', session_id, toString(trace_id))` exactly — both sides
/// must derive the same key from the same span row.
pub fn group_id(session_id: &str, trace_id: Uuid) -> String {
    if session_id.is_empty() {
        trace_id.to_string()
    } else {
        session_id.to_string()
    }
}

pub fn span_group_id(span: &Span) -> String {
    group_id(
        span.attributes.session_id().as_deref().unwrap_or(""),
        span.trace_id,
    )
}

pub fn content_hash(value: &Value) -> ContentHash {
    *blake3::hash(canonical_json(value).as_bytes()).as_bytes()
}

/// JSON with sorted object keys — stable hash identity across field-order-only diffs.
pub fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            let mut out = String::from("{");
            for (i, (k, v)) in entries.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(
                    &serde_json::to_string(k)
                        .expect("serde_json::to_string of a String is infallible"),
                );
                out.push(':');
                out.push_str(&canonical_json(v));
            }
            out.push('}');
            out
        }
        Value::Array(items) => {
            let mut out = String::from("[");
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_json(v));
            }
            out.push(']');
            out
        }
        _ => serde_json::to_string(value)
            .expect("serde_json::to_string of a JSON scalar is infallible"),
    }
}

/// Debugger replay-cache key (LAM-1715): hash of the whole message array with
/// every `role == "system"` message dropped, so the agent editing its own system
/// prompt between iterations doesn't change the key. The SDK mirrors this
/// exactly; it is deliberately not `prompt_hash::extract_system_message`.
pub fn debug_input_hash(input: &Value) -> String {
    let messages = match input.as_array() {
        Some(arr) => Value::Array(
            arr.iter()
                .filter(|m| m.get("role").and_then(|r| r.as_str()) != Some("system"))
                .cloned()
                .collect(),
        ),
        None => input.clone(),
    };
    hex::encode(content_hash(&messages))
}

fn storage_seen_key(project_id: Uuid, group_id: &str, hash: &ContentHash) -> String {
    format!(
        "{DEDUP_STORAGE_SEEN_CACHE_KEY}:{}:{group_id}:{}",
        project_id.to_string(),
        hex::encode(hash)
    )
}

fn trace_new_key(project_id: Uuid, trace_id: Uuid, hash: &ContentHash) -> String {
    format!(
        "{DEDUP_TRACE_NEW_CACHE_KEY}:{}:{}:{}",
        project_id.to_string(),
        trace_id.to_string(),
        hex::encode(hash)
    )
}

/// A Redis error reads as "unseen": the cost is a redundant insert the
/// ReplacingMergeTree collapses, never a missing row.
async fn is_seen(cache: &Cache, key: &str) -> bool {
    cache.exists(key).await.unwrap_or(false)
}

/// The producer's seen-lookups for one queue message. A content some span of the
/// message already carries counts as seen for the spans after it: the consumer
/// flushes or retries a queue message as a whole, so the reference can't land
/// without the content. Redis is asked about each key once.
pub struct SeenLookup<'a> {
    cache: &'a Cache,
    storage: HashMap<StorageScope, HashMap<ContentHash, bool>>,
    trace_new: HashMap<TraceScope, HashMap<ContentHash, bool>>,
}

#[derive(PartialEq, Eq, Hash)]
struct StorageScope {
    project_id: Uuid,
    group_id: String,
}

#[derive(PartialEq, Eq, Hash)]
struct TraceScope {
    project_id: Uuid,
    trace_id: Uuid,
}

/// [`SeenLookup`] for one span's contents.
struct SpanLookup<'l> {
    cache: &'l Cache,
    project_id: Uuid,
    trace_id: Uuid,
    group_id: String,
    /// Whether the consumer stores the span, so later spans may rely on what it
    /// carries. One it only bills never reaches the content tables.
    recorded: bool,
    storage: &'l mut HashMap<ContentHash, bool>,
    trace_new: &'l mut HashMap<ContentHash, bool>,
}

struct Seen {
    in_storage: bool,
    in_trace: bool,
}

impl<'a> SeenLookup<'a> {
    pub fn new(cache: &'a Cache) -> Self {
        Self {
            cache,
            storage: HashMap::new(),
            trace_new: HashMap::new(),
        }
    }

    fn for_span(&mut self, span: &Span) -> SpanLookup<'_> {
        let group_id = span_group_id(span);
        let storage_scope = StorageScope {
            project_id: span.project_id,
            group_id: group_id.clone(),
        };
        let trace_scope = TraceScope {
            project_id: span.project_id,
            trace_id: span.trace_id,
        };
        SpanLookup {
            cache: self.cache,
            project_id: span.project_id,
            trace_id: span.trace_id,
            group_id,
            recorded: span.should_record_to_clickhouse(),
            storage: self.storage.entry(storage_scope).or_default(),
            trace_new: self.trace_new.entry(trace_scope).or_default(),
        }
    }
}

impl SpanLookup<'_> {
    /// The span carries the content on whichever axis it is unseen.
    async fn message(&mut self, hash: &ContentHash) -> Seen {
        let in_storage = async {
            match self.storage.get(hash) {
                Some(&seen) => seen,
                None => {
                    let key = storage_seen_key(self.project_id, &self.group_id, hash);
                    is_seen(self.cache, &key).await
                }
            }
        };
        let in_trace = async {
            match self.trace_new.get(hash) {
                Some(&seen) => seen,
                None => {
                    let key = trace_new_key(self.project_id, self.trace_id, hash);
                    is_seen(self.cache, &key).await
                }
            }
        };
        let (in_storage, in_trace) = tokio::join!(in_storage, in_trace);
        self.storage.insert(*hash, in_storage || self.recorded);
        self.trace_new.insert(*hash, in_trace || self.recorded);
        Seen {
            in_storage,
            in_trace,
        }
    }

    /// Tool definitions are not searchable, so they have the storage axis only.
    async fn tools_in_storage(&mut self, hash: &ContentHash) -> bool {
        let seen = match self.storage.get(hash) {
            Some(&seen) => seen,
            None => {
                let key = storage_seen_key(self.project_id, &self.group_id, hash);
                is_seen(self.cache, &key).await
            }
        };
        self.storage.insert(*hash, seen || self.recorded);
        seen
    }
}

/// One side of a span's content; tool definitions go with the input.
pub struct ContentField {
    pub span_idx: usize,
    pub is_output: bool,
}

/// Every span's input and output in the order their content came to exist, so
/// that of several copies the earliest is the one kept, whatever order the
/// spans arrive in (an import may list the newest first).
pub fn fields_by_content_time<'a>(spans: impl Iterator<Item = &'a Span>) -> Vec<ContentField> {
    let mut timed: Vec<(DateTime<Utc>, ContentField)> = spans
        .enumerate()
        .flat_map(|(span_idx, span)| {
            [false, true].map(|is_output| {
                let field = ContentField {
                    span_idx,
                    is_output,
                };
                (content_time(span, is_output), field)
            })
        })
        .collect();
    // Stable: a tie keeps arrival order.
    timed.sort_by_key(|(time, _)| *time);
    timed.into_iter().map(|(_, field)| field).collect()
}

/// When a span's content came to exist: its start for the input, its end for
/// the output, so a long agent-loop span's outputs sort after the spans nested
/// inside it. The end is clamped to the start: an unset OTLP end (epoch) or a
/// skewed one would otherwise win earliest-wins for good.
fn content_time(span: &Span, is_output: bool) -> DateTime<Utc> {
    if is_output {
        span.end_time.max(span.start_time)
    } else {
        span.start_time
    }
}

/// Redis stamps for one consumer flush. Stamped only after both backing tables
/// are durable: `s2:` keys are backed by `unique_content`, `tn:` keys by
/// `spans.*_new_message_indices`, and a key without its row would make later
/// spans skip content that never landed.
#[derive(Default)]
pub struct SeenMarks {
    storage_keys: Vec<String>,
    trace_new_keys: Vec<String>,
}

impl SeenMarks {
    pub fn is_empty(&self) -> bool {
        self.storage_keys.is_empty() && self.trace_new_keys.is_empty()
    }

    pub fn storage(&mut self, project_id: Uuid, group_id: &str, hash: &ContentHash) {
        self.storage_keys
            .push(storage_seen_key(project_id, group_id, hash));
    }

    pub fn trace_new(&mut self, project_id: Uuid, trace_id: Uuid, hash: &ContentHash) {
        self.trace_new_keys
            .push(trace_new_key(project_id, trace_id, hash));
    }

    /// Best-effort: a failed chunk only costs its keys a redundant insert later.
    #[tracing::instrument(
        skip_all,
        fields(keys_count = self.storage_keys.len() + self.trace_new_keys.len())
    )]
    pub async fn stamp(&self, cache: &Cache) {
        stamp_keys(cache, &self.storage_keys, *STORAGE_SEEN_TTL_SECONDS).await;
        stamp_keys(cache, &self.trace_new_keys, *TRACE_NEW_TTL_SECONDS).await;
    }
}

async fn stamp_keys(cache: &Cache, keys: &[String], ttl_seconds: u64) {
    for chunk in keys.chunks(STAMP_BATCH_SIZE) {
        let entries: Vec<(&str, &str)> = chunk.iter().map(|k| (k.as_str(), "1")).collect();
        let _ = cache.batch_insert_with_ttl(&entries, ttl_seconds).await;
    }
}

/// Where a shared row's content appeared: the `trajectory_content` columns
/// `unique_content` does not have. `start_time` is the [`content_time`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContentOrigin {
    pub start_time: DateTime<Utc>,
    pub trace_id: Uuid,
    pub span_id: Uuid,
    pub position: u32,
    pub is_output: bool,
    /// A `prompt_hash::Role` or `trajectory_content::TOOL_DEFINITIONS_ROLE`.
    pub role: i8,
}

impl ContentOrigin {
    pub fn new(span: &Span, position: u32, is_output: bool, role: i8) -> Self {
        Self {
            start_time: content_time(span, is_output),
            trace_id: span.trace_id,
            span_id: span.span_id,
            position,
            is_output,
            role,
        }
    }
}

/// Rows headed for `unique_content` in one flush. Input, output and tool
/// content share it, so a hash referenced by several spans or fields is inserted
/// and billed once — to the first referrer in batch order.
/// `origins` is aligned with `rows` and holds each key's earliest occurrence
/// in the flush, the one `trajectory_content` keeps.
#[derive(Default)]
pub struct SharedContentBatch {
    rows: Vec<CHUniqueContent>,
    origins: Vec<ContentOrigin>,
    keys: HashMap<(Uuid, String, ContentHash), usize>,
}

impl SharedContentBatch {
    /// Bytes newly added; 0 when the key was already in the batch.
    pub fn insert(
        &mut self,
        project_id: Uuid,
        group_id: &str,
        hash: ContentHash,
        content: &str,
        origin: ContentOrigin,
    ) -> usize {
        let key = (project_id, group_id.to_string(), hash);
        if let Some(&idx) = self.keys.get(&key) {
            if origin.start_time < self.origins[idx].start_time {
                self.origins[idx] = origin;
            }
            return 0;
        }
        self.keys.insert(key, self.rows.len());
        self.rows.push(CHUniqueContent::new(
            project_id,
            group_id.to_string(),
            hash,
            content.to_string(),
        ));
        self.origins.push(origin);
        content.len()
    }

    pub fn rows(&self) -> &[CHUniqueContent] {
        &self.rows
    }

    /// Mutable for the PII redactor, which rewrites `content` in place.
    pub fn rows_mut(&mut self) -> &mut Vec<CHUniqueContent> {
        &mut self.rows
    }

    /// `skip(row_index)` withholds the mark: an unmarked row is a storage
    /// miss for the next occurrence and gets re-inserted.
    pub fn storage_marks(&self, marks: &mut SeenMarks, skip: impl Fn(usize) -> bool) {
        for (i, row) in self.rows.iter().enumerate() {
            if !skip(i) {
                marks.storage(row.project_id, &row.group_id, &row.content_hash);
            }
        }
    }

    /// The `trajectory_content` rows for [`Self::rows`], built after PII
    /// redaction. A row whose redaction failed is written unchecked
    /// (`pii_checked = false`) and, since the earliest occurrence wins in that
    /// table, stays that way: an accepted risk.
    pub fn trajectory_rows(&self) -> Vec<CHTrajectoryContent> {
        self.rows
            .iter()
            .zip(&self.origins)
            .map(|(row, origin)| CHTrajectoryContent {
                project_id: row.project_id,
                session_id: row.group_id.clone(),
                content_hash: row.content_hash,
                content: row.content.clone(),
                content_masks: row.content_masks.clone(),
                pii_checked: row.pii_checked,
                start_time: chrono_to_nanoseconds(origin.start_time),
                trace_id: origin.trace_id,
                span_id: origin.span_id,
                position: origin.position,
                is_output: origin.is_output,
                role: origin.role,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn group_is_session_when_present_else_trace() {
        let trace_id = Uuid::new_v4();
        assert_eq!(group_id("sess-1", trace_id), "sess-1");
        // Hyphenated lowercase — what ClickHouse `toString(UUID)` yields.
        assert_eq!(group_id("", trace_id), trace_id.to_string());
    }

    #[test]
    fn top_level_key_order_is_normalized() {
        let a = json!({"role": "user", "content": "hi"});
        let b = json!({"content": "hi", "role": "user"});
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(canonical_json(&a), r#"{"content":"hi","role":"user"}"#);
    }

    #[test]
    fn nested_object_keys_are_sorted_at_every_depth() {
        let v = json!({
            "z": {"b": 1, "a": {"y": 2, "x": 1}},
            "a": [{"k": 2, "j": 1}],
        });
        assert_eq!(
            canonical_json(&v),
            r#"{"a":[{"j":1,"k":2}],"z":{"a":{"x":1,"y":2},"b":1}}"#
        );
    }

    #[test]
    fn array_element_order_is_preserved() {
        assert_eq!(canonical_json(&json!([3, 1, 2])), "[3,1,2]");
        assert_ne!(
            canonical_json(&json!([3, 1, 2])),
            canonical_json(&json!([1, 2, 3]))
        );
    }

    #[test]
    fn content_hash_is_stable_across_field_order() {
        let a = json!({"role": "user", "content": [{"type": "text", "text": "hi"}]});
        let b = json!({"content": [{"text": "hi", "type": "text"}], "role": "user"});
        assert_eq!(content_hash(&a), content_hash(&b));
    }

    fn origin(start_time: DateTime<Utc>) -> ContentOrigin {
        ContentOrigin {
            start_time,
            trace_id: Uuid::new_v4(),
            span_id: Uuid::new_v4(),
            position: 0,
            is_output: false,
            role: 2,
        }
    }

    #[test]
    fn shared_batch_inserts_and_bills_each_key_once() {
        let project_id = Uuid::new_v4();
        let hash = content_hash(&json!({"role": "user"}));
        let now = Utc::now();
        let mut batch = SharedContentBatch::default();
        assert_eq!(batch.insert(project_id, "g", hash, "abc", origin(now)), 3);
        assert_eq!(batch.insert(project_id, "g", hash, "abc", origin(now)), 0);
        // Same hash under another group is a different row.
        assert_eq!(batch.insert(project_id, "h", hash, "abc", origin(now)), 3);
        assert_eq!(batch.rows().len(), 2);

        let mut marks = SeenMarks::default();
        batch.storage_marks(&mut marks, |_| false);
        assert_eq!(marks.storage_keys.len(), 2);
        assert!(marks.storage_keys[0].starts_with("s2:"));

        let mut marks = SeenMarks::default();
        batch.storage_marks(&mut marks, |i| i == 0);
        assert_eq!(marks.storage_keys.len(), 1);
    }

    #[test]
    fn output_origin_is_the_span_end_never_before_its_start() {
        let start = Utc::now();
        let mut span = Span {
            start_time: start,
            end_time: start + chrono::Duration::seconds(5),
            ..Default::default()
        };
        assert_eq!(ContentOrigin::new(&span, 0, false, 2).start_time, start);
        assert_eq!(
            ContentOrigin::new(&span, 0, true, 3).start_time,
            span.end_time
        );
        // Unset OTLP end (epoch) and a skewed end both fall back to the start.
        for end_time in [DateTime::UNIX_EPOCH, start - chrono::Duration::seconds(1)] {
            span.end_time = end_time;
            assert_eq!(ContentOrigin::new(&span, 0, true, 3).start_time, start);
        }
    }

    #[test]
    fn trajectory_rows_keep_the_earliest_origin_and_redacted_content() {
        let project_id = Uuid::new_v4();
        let hash = content_hash(&json!({"role": "user"}));
        let now = Utc::now();
        let later = origin(now);
        let earlier = origin(now - chrono::Duration::seconds(1));
        let mut batch = SharedContentBatch::default();
        batch.insert(project_id, "g", hash, "raw", later);
        batch.insert(project_id, "g", hash, "raw", earlier);
        batch.insert(project_id, "g", hash, "raw", origin(now));
        batch.insert(project_id, "h", hash, "raw", later);
        batch.rows_mut()[0].content = "[REDACTED]".to_string();
        batch.rows_mut()[0].content_masks = vec![(0, 10, "NAME".to_string())];
        batch.rows_mut()[0].pii_checked = true;

        let rows = batch.trajectory_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].session_id, "g");
        assert_eq!(rows[0].span_id, earlier.span_id);
        assert_eq!(
            rows[0].start_time,
            chrono_to_nanoseconds(earlier.start_time)
        );
        assert_eq!(rows[0].content, "[REDACTED]");
        assert_eq!(rows[0].content_masks.len(), 1);
        assert!(rows[0].pii_checked);
        assert_eq!(rows[1].span_id, later.span_id);
    }
}

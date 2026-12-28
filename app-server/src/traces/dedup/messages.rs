//! Per-message dedup of an LLM span's `input` / `output` arrays.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    ContentHash, ContentOrigin, SeenLookup, SeenMarks, SharedContentBatch, ai_sdk_turn,
    content_hash, debug_input_hash, shared::SharedMessage, span_group_id,
};
use crate::{
    db::spans::Span,
    traces::{
        prompt_hash::{self, Role},
        span_attributes::{
            GEN_AI_RESPONSE_FINISH_REASONS, SPAN_DEBUG_INPUT_HASH, SPAN_DEBUG_OUTPUT_TEXT_BLOCKS,
        },
    },
    utils::{estimate_json_size, sanitize_string},
};

/// Producer's verdict for one message array, on two independent axes.
/// `trace_new_indices` are the positions this trace hasn't seen yet (search);
/// `storage_miss_indices` are the positions absent from `unique_content`
/// under the span's group (insert). Neither implies the other: the group can
/// change mid-trace (late session adopt, expired hint), so a trace-seen hash
/// may still be missing under the current group. `contents` carries the JSON
/// for every position in either list; everything else rides as hashes only,
/// because it is stored already or an earlier span of the same queue message
/// carries it ([`SeenLookup`]).
/// `size_bytes` is the whole array's raw JSON size: the producer strips the
/// field off the span, so this is all the consumer has for
/// `original_size_bytes`. `roles` is aligned with `hashes` (`Role` values);
/// a legacy producer sends none.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct MessageDedup {
    pub hashes: Vec<ContentHash>,
    #[serde(default)]
    pub roles: Vec<i8>,
    #[serde(default)]
    pub trace_new_indices: Vec<u16>,
    #[serde(default)]
    pub storage_miss_indices: Vec<u16>,
    #[serde(default)]
    pub contents: BTreeMap<u16, String>,
    #[serde(default)]
    pub size_bytes: usize,
}

/// Keys that end a turn: a response puts them on its message, and some
/// instrumentations keep them when they re-send that turn in the next call's
/// input, others don't.
const TURN_END_KEYS: [&str; 2] = ["finish_reason", "stop_reason"];

const CACHE_CONTROL_KEY: &str = "cache_control";

/// [`build_message_dedup`] for an LLM span's input, after [`normalize_turn`]
/// on each message. When that changed a message, the stored input no longer
/// hashes to the debugger replay key the SDK computes from the input as sent,
/// so that key is stamped on the span first (`lmnr.span.debug_input_hash`).
pub async fn build_input_dedup(
    span: &mut Span,
    lookup: &mut SeenLookup<'_>,
) -> Option<MessageDedup> {
    if span.is_llm_span()
        && let Some(input) = span.input.as_mut()
        && let Value::Array(items) = &*input
        && items.iter().any(needs_normalizing)
    {
        span.attributes.raw_attributes.insert(
            SPAN_DEBUG_INPUT_HASH.to_string(),
            Value::String(debug_input_hash(input)),
        );
        if let Value::Array(items) = input {
            for item in items {
                normalize_turn(item);
            }
        }
    }
    build_message_dedup(span, span.input.as_ref(), lookup, false).await
}

/// [`build_message_dedup`] for an LLM span's output, after [`normalize_turn`]
/// on each message. The turn-end reasons it drops move to
/// `gen_ai.response.finish_reasons` unless the span already sets it, and the
/// positions whose text block became a string are stamped for debugger replay
/// (`lmnr.span.debug_output_text_blocks`).
pub async fn build_output_dedup(
    span: &mut Span,
    lookup: &mut SeenLookup<'_>,
) -> Option<MessageDedup> {
    if span.is_llm_span()
        && let Some(Value::Array(items)) = span.output.as_mut()
    {
        let mut reasons: Vec<Value> = Vec::new();
        let mut text_blocks: Vec<usize> = Vec::new();
        for (idx, item) in items.iter_mut().enumerate() {
            let turn = normalize_turn(item);
            reasons.extend(turn.end_reasons);
            if turn.unwrapped_text_block {
                text_blocks.push(idx);
            }
        }
        if !text_blocks.is_empty() {
            span.attributes.raw_attributes.insert(
                SPAN_DEBUG_OUTPUT_TEXT_BLOCKS.to_string(),
                Value::from(text_blocks),
            );
        }
        if !reasons.is_empty() {
            span.attributes
                .raw_attributes
                .entry(GEN_AI_RESPONSE_FINISH_REASONS.to_string())
                .or_insert(Value::Array(reasons));
        }
    }
    build_message_dedup(span, span.output.as_ref(), lookup, true).await
}

/// What [`normalize_turn`] took off a message that the span still needs.
#[derive(Default)]
pub(super) struct NormalizedTurn {
    /// Non-empty `finish_reason` / `stop_reason` values.
    end_reasons: Vec<Value>,
    /// `content` was a single text block and is now its text.
    unwrapped_text_block: bool,
}

/// Drops what instrumentations disagree on between a turn as returned and the
/// same turn re-sent as history, so both hash and store the same:
/// - top-level `finish_reason` / `stop_reason`;
/// - an empty `content` (`""` / `null`) next to non-empty `tool_calls`;
/// - `caller: {"type": "direct"}` on Anthropic `tool_use` parts, the default
///   a programmatic (code-execution) caller is distinguished from;
/// - `cache_control` on the message or its content parts: Anthropic prompt-cache
///   breakpoints move to the newest blocks each turn and differ by ttl between
///   agents, so one turn carries different markers in different requests;
/// - AI SDK assistant parts take the shape the SDK re-sends them in
///   ([`ai_sdk_turn`]);
/// - `content` left with a single plain text block becomes its text: a marker
///   can only sit on a block, so agents send a string as one while it is cached.
///
/// Only message-shaped items (a top-level `role`) are touched; OpenAI choices
/// and Gemini candidates never equal an input message anyway.
pub(super) fn normalize_turn(item: &mut Value) -> NormalizedTurn {
    let mut turn = NormalizedTurn::default();
    let Some(message) = item.as_object_mut().filter(|m| m.contains_key("role")) else {
        return turn;
    };
    for key in TURN_END_KEYS {
        // `shift_remove`: `remove` is `swap_remove` under `preserve_order`.
        match message.shift_remove(key) {
            Some(Value::String(reason)) if !reason.is_empty() => {
                turn.end_reasons.push(Value::String(reason))
            }
            _ => {}
        }
    }
    message.shift_remove(CACHE_CONTROL_KEY);
    let ai_sdk = ai_sdk_turn::is_ai_sdk_assistant(message);
    if let Some(Value::Array(parts)) = message.get_mut("content") {
        for part in parts.iter_mut().filter_map(Value::as_object_mut) {
            part.shift_remove(CACHE_CONTROL_KEY);
            if is_direct_tool_use(part) {
                part.shift_remove("caller");
            }
        }
        if ai_sdk {
            ai_sdk_turn::normalize(parts);
        }
    }
    if let Some(content) = message.get_mut("content")
        && let Some(text) = single_text_block(content).map(str::to_owned)
    {
        *content = Value::String(text);
        turn.unwrapped_text_block = true;
    }
    // Last, so an empty text block next to `tool_calls` goes too.
    if empty_content_next_to_tool_calls(message) {
        message.shift_remove("content");
    }
    turn
}

/// Whether [`normalize_turn`] would change `item`.
fn needs_normalizing(item: &Value) -> bool {
    let Some(message) = item.as_object().filter(|m| m.contains_key("role")) else {
        return false;
    };
    let parts = message
        .get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    TURN_END_KEYS.iter().any(|key| message.contains_key(*key))
        || message.contains_key(CACHE_CONTROL_KEY)
        || empty_content_next_to_tool_calls(message)
        || message.get("content").and_then(single_text_block).is_some()
        || parts
            .iter()
            .filter_map(Value::as_object)
            .any(|part| part.contains_key(CACHE_CONTROL_KEY) || is_direct_tool_use(part))
        || (ai_sdk_turn::is_ai_sdk_assistant(message) && ai_sdk_turn::needs_normalizing(parts))
}

/// The text of `content` holding one `{"type": "text", "text": …}` block and
/// nothing else. A block with any other field (`citations`, `providerOptions`)
/// has no string form. Neither does text that is itself a JSON array of
/// objects: readers decode such a string as content parts.
fn single_text_block(content: &Value) -> Option<&str> {
    let [Value::Object(part)] = content.as_array()?.as_slice() else {
        return None;
    };
    if part.len() != 2 || part.get("type").and_then(Value::as_str) != Some("text") {
        return None;
    }
    let text = part.get("text")?.as_str()?;
    let reads_as_parts = text.trim_start().starts_with('[')
        && serde_json::from_str::<Vec<Map<String, Value>>>(text).is_ok_and(|p| !p.is_empty());
    (!reads_as_parts).then_some(text)
}

fn empty_content_next_to_tool_calls(message: &Map<String, Value>) -> bool {
    message
        .get("content")
        .is_some_and(|c| c.is_null() || c.as_str() == Some(""))
        && message
            .get("tool_calls")
            .and_then(Value::as_array)
            .is_some_and(|calls| !calls.is_empty())
}

fn is_direct_tool_use(part: &Map<String, Value>) -> bool {
    part.get("type").and_then(Value::as_str) == Some("tool_use")
        && part
            .get("caller")
            .and_then(Value::as_object)
            .is_some_and(|caller| {
                caller.len() == 1 && caller.get("type").and_then(Value::as_str) == Some("direct")
            })
}

/// Producer-side: hash each message and consult both Redis axes. `None` when
/// the span isn't an LLM span or `value` isn't a non-empty array — an empty
/// `Some([])` keeps its wire shape so `CHSpan.input/output` round-trips as `[]`.
/// LLM spans go through [`build_input_dedup`] / [`build_output_dedup`].
pub async fn build_message_dedup(
    span: &Span,
    value: Option<&Value>,
    lookup: &mut SeenLookup<'_>,
    is_output: bool,
) -> Option<MessageDedup> {
    if !span.is_llm_span() {
        return None;
    }
    let items = match value? {
        Value::Array(items) if !items.is_empty() => items,
        _ => return None,
    };
    let messages = items
        .iter()
        .map(|item| (item, MessageFacts::of(item, is_output)));
    Some(dedup_messages(span, messages, lookup).await)
}

/// [`build_input_dedup`] for an input the converter shares between spans.
pub async fn build_shared_input_dedup(
    span: &Span,
    input: &[Arc<SharedMessage>],
    lookup: &mut SeenLookup<'_>,
) -> Option<MessageDedup> {
    if !span.is_llm_span() {
        return None;
    }
    let messages = input.iter().map(|message| (&message.value, message.facts));
    Some(dedup_messages(span, messages, lookup).await)
}

/// What a verdict needs to know of a message besides its text.
#[derive(Clone, Copy)]
pub struct MessageFacts {
    pub(super) hash: ContentHash,
    role: i8,
    size_bytes: usize,
}

impl MessageFacts {
    pub(super) fn of(message: &Value, is_output: bool) -> Self {
        Self {
            hash: content_hash(message),
            role: prompt_hash::message_role(message, is_output) as i8,
            size_bytes: estimate_json_size(message),
        }
    }
}

/// A message as it is stored: ingest-order JSON (serde `preserve_order`), so
/// reads reconstruct byte-identical to the non-dedup path. Only the hash is
/// canonical.
pub(super) fn stored_content(message: &Value) -> String {
    sanitize_string(&message.to_string())
}

async fn dedup_messages<'a>(
    span: &Span,
    messages: impl Iterator<Item = (&'a Value, MessageFacts)>,
    lookup: &mut SeenLookup<'_>,
) -> MessageDedup {
    let mut lookup = lookup.for_span(span);
    let mut dedup = MessageDedup {
        hashes: Vec::with_capacity(messages.size_hint().0),
        roles: Vec::with_capacity(messages.size_hint().0),
        trace_new_indices: Vec::new(),
        storage_miss_indices: Vec::new(),
        contents: BTreeMap::new(),
        size_bytes: 0,
    };
    let mut seen_in_span: HashSet<ContentHash> = HashSet::new();

    for (idx, (message, facts)) in messages.enumerate() {
        dedup.hashes.push(facts.hash);
        dedup.roles.push(facts.role);
        dedup.size_bytes += facts.size_bytes;
        let Ok(pos) = u16::try_from(idx) else {
            continue;
        };
        if !seen_in_span.insert(facts.hash) {
            continue;
        }

        // Both axes for every message: the span's group may differ from the
        // one an earlier span in this trace stored the hash under.
        let seen = lookup.message(&facts.hash).await;
        if !seen.in_trace {
            dedup.trace_new_indices.push(pos);
        }
        if !seen.in_storage {
            dedup.storage_miss_indices.push(pos);
        }
        if !seen.in_trace || !seen.in_storage {
            dedup.contents.insert(pos, stored_content(message));
        }
    }
    dedup
}

/// Consumer-side resolution of one field's verdicts across a batch, every
/// `Vec` aligned with the spans slice it was built from. `span_content_bytes`
/// is what each span newly added to the shared batch (a hash shared within the
/// flush bills its first referrer only). `span_trace_new_contents` is aligned
/// with `span_new_indices` and feeds Quickwit; positions that are also
/// storage-miss duplicate the shared row — the PII redactor rewrites both.
/// `span_roles` is aligned with `span_hashes`, or empty when the producer sent
/// no roles for that span.
pub struct MessageBatch {
    pub span_hashes: Vec<Vec<ContentHash>>,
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
        is_output: bool,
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
            let roles = if dedup.roles.len() == dedup.hashes.len() {
                dedup.roles.iter().map(|&r| known_role(r)).collect()
            } else {
                Vec::new()
            };

            // Bounds-checked: a malformed wire verdict skips its bad entries
            // instead of panicking and requeueing the whole flush forever.
            let mut content_bytes = 0;
            for &pos in &dedup.storage_miss_indices {
                let (Some(&hash), Some(content)) =
                    (dedup.hashes.get(pos as usize), dedup.contents.get(&pos))
                else {
                    continue;
                };
                let role = roles
                    .get(pos as usize)
                    .copied()
                    .unwrap_or(Role::Other as i8);
                let origin = ContentOrigin::new(span, pos.into(), is_output, role);
                content_bytes += shared.insert(span.project_id, &group_id, hash, content, origin);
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
            batch.span_roles.push(roles);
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

/// The roles' `Enum8` columns reject any other value, and a rejected insert
/// requeues the whole span batch until the queue drops it.
fn known_role(role: i8) -> i8 {
    if (Role::Other as i8..=Role::Tool as i8).contains(&role) {
        role
    } else {
        Role::Other as i8
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use uuid::Uuid;

    use super::{
        super::{storage_seen_key, trace_new_key},
        *,
    };
    use crate::{
        cache::{Cache, CacheTrait, in_memory::InMemoryCache},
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
            roles: vec![Role::User as i8],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![],
            contents: BTreeMap::from([(0, "{}".to_string())]),
            size_bytes: 4,
        };
        let back: MessageDedup =
            serde_json::from_str(&serde_json::to_string(&dedup).unwrap()).unwrap();
        assert_eq!(back.trace_new_indices, vec![0]);
        assert_eq!(back.storage_miss_indices, Vec::<u16>::new());
        assert_eq!(back.contents.get(&0).map(String::as_str), Some("{}"));
        assert_eq!(back.roles, vec![Role::User as i8]);

        let zero_hash = format!("[{}]", vec!["0"; 32].join(","));
        let minimal: MessageDedup =
            serde_json::from_str(&format!(r#"{{"hashes":[{zero_hash}]}}"#)).unwrap();
        assert!(minimal.trace_new_indices.is_empty());
        assert!(minimal.storage_miss_indices.is_empty());
        assert!(minimal.contents.is_empty());
        assert!(minimal.roles.is_empty(), "legacy producers send no roles");
    }

    #[tokio::test]
    async fn returns_none_for_empty_input_array() {
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([]));
        assert!(
            build_message_dedup(
                &span,
                span.input.as_ref(),
                &mut SeenLookup::new(&make_cache()),
                false
            )
            .await
            .is_none()
        );
    }

    fn llm_output_span(output: Value) -> Span {
        let mut span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([]));
        span.output = Some(output);
        span
    }

    #[tokio::test]
    async fn output_turn_hashes_like_its_copy_in_the_next_input() {
        // OTel GenAI: the output adds `finish_reason` (sometimes `""`).
        let next_input = json!({"role": "assistant", "parts": [{"type": "text", "content": "a"}]});
        let mut span = llm_output_span(json!([
            {"role": "assistant", "parts": [{"type": "text", "content": "a"}], "finish_reason": "stop"},
            {"role": "assistant", "parts": [{"type": "text", "content": "b"}], "finish_reason": ""},
        ]));
        let dedup = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], content_hash(&next_input));
        assert_eq!(
            dedup.contents[&0],
            r#"{"role":"assistant","parts":[{"type":"text","content":"a"}]}"#
        );
        assert_eq!(dedup.roles, vec![Role::Assistant as i8; 2]);
        assert_eq!(
            span.attributes.raw_attributes[GEN_AI_RESPONSE_FINISH_REASONS],
            json!(["stop"])
        );
    }

    #[tokio::test]
    async fn stripped_reason_never_overrides_the_span_s_own() {
        let mut span = llm_output_span(json!([
            {"role": "assistant", "content": [{"type": "text", "text": "a"}], "stop_reason": "tool_use"},
        ]));
        span.attributes.raw_attributes.insert(
            GEN_AI_RESPONSE_FINISH_REASONS.to_string(),
            json!(["end_turn"]),
        );
        let dedup = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.contents[&0], r#"{"role":"assistant","content":"a"}"#);
        assert_eq!(
            span.attributes.raw_attributes[GEN_AI_RESPONSE_FINISH_REASONS],
            json!(["end_turn"])
        );
    }

    #[tokio::test]
    async fn empty_content_goes_only_next_to_tool_calls() {
        let mut span = llm_output_span(json!([
            {"role": "assistant", "content": "", "tool_calls": [{"id": "c"}], "refusal": null},
            {"role": "assistant", "content": null, "tool_calls": []},
            {"role": "assistant", "content": ""},
        ]));
        let dedup = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        // Key order is kept: `shift_remove`, not `swap_remove`.
        assert_eq!(
            dedup.contents[&0],
            r#"{"role":"assistant","tool_calls":[{"id":"c"}],"refusal":null}"#
        );
        assert_eq!(
            dedup.contents[&1],
            r#"{"role":"assistant","content":null,"tool_calls":[]}"#
        );
        assert_eq!(dedup.contents[&2], r#"{"role":"assistant","content":""}"#);
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(GEN_AI_RESPONSE_FINISH_REASONS)
        );
    }

    #[tokio::test]
    async fn roleless_output_items_are_left_as_sent() {
        let choice = json!({"finish_reason": "stop", "index": 0, "message": {"role": "assistant", "content": "a"}});
        let part = json!({"type": "tool_use", "id": "t", "name": "n", "input": {}});
        let mut span = llm_output_span(json!([choice.clone(), part.clone()]));
        let dedup = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(
            dedup.hashes,
            vec![content_hash(&choice), content_hash(&part)]
        );
        assert_eq!(dedup.roles, vec![Role::Assistant as i8; 2]);
    }

    /// Some instrumentations keep the turn-end keys when they re-send a turn,
    /// others drop them, so both sides normalise (4375159e re-sends
    /// `finish_reason`, c5fce4c7 `content: null`, c11e9ede adds `caller`).
    #[tokio::test]
    async fn input_turns_hash_like_the_normalised_output() {
        let output = json!([
            {"role": "assistant", "parts": [{"type": "text", "content": "a"}], "finish_reason": "stop"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "n", "input": {}}]},
            {"role": "assistant", "content": "", "tool_calls": [{"id": "c"}]},
        ]);
        let input = json!([
            {"role": "assistant", "parts": [{"type": "text", "content": "a"}], "finish_reason": "stop"},
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "n", "input": {}, "caller": {"type": "direct"}}]},
            {"role": "assistant", "content": null, "tool_calls": [{"id": "c"}]},
        ]);
        let mut out_span = llm_output_span(output);
        let out = build_output_dedup(&mut out_span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        let mut in_span = llm_span(Uuid::new_v4(), Uuid::new_v4(), input.clone());
        let dedup = build_input_dedup(&mut in_span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes, out.hashes);
        assert_eq!(dedup.contents, out.contents);
        assert_eq!(dedup.roles, vec![Role::Assistant as i8; 3]);
        // Input reasons are history, not this span's response.
        let attributes = &in_span.attributes.raw_attributes;
        assert!(!attributes.contains_key(GEN_AI_RESPONSE_FINISH_REASONS));
        // The debugger still keys the replay by the input as the SDK sent it.
        assert_eq!(
            attributes[SPAN_DEBUG_INPUT_HASH],
            json!(debug_input_hash(&input))
        );
    }

    /// AI SDK v7 (111d5aa8), recorded from a real two-step `generateText` by
    /// lmnr-ts before it shaped outputs: the output is the step's content parts
    /// as returned, the next input the prompt the SDK built from them. Covers
    /// the `providerOptions` rename, tool-call display fields, sources, empty
    /// text, and an invalid call's unparsable input. An output already in the
    /// prompt shape (later lmnr-ts) stays as is.
    #[tokio::test]
    async fn ai_sdk_turns_hash_like_their_next_prompt() {
        let reasoning = json!({"type": "reasoning", "text": "think", "providerMetadata": {"anthropic": {"k": "sig"}}});
        let text = json!({"type": "text", "text": "Looking.", "providerMetadata": {"anthropic": {"k": "t"}}});
        let response_only = [
            json!({"type": "text", "text": ""}),
            json!({"type": "source", "sourceType": "url", "id": "s1", "url": "https://example.com", "title": "Example"}),
        ];
        let calls = [
            (
                json!({"type": "tool-call", "toolCallId": "c1", "toolName": "get_components",
                    "input": {"q": "x"}, "providerMetadata": {"anthropic": {"k": "caller"}},
                    "toolMetadata": {"source": "mcp"}, "title": "Get components"}),
                json!({"type": "tool-call", "toolCallId": "c1", "toolName": "get_components",
                    "input": {"q": "x"}, "providerOptions": {"anthropic": {"k": "caller"}}}),
            ),
            (
                json!({"type": "tool-call", "toolCallId": "c1", "toolName": "nope",
                    "input": "not json", "dynamic": true, "invalid": true,
                    "error": {"name": "AI_NoSuchToolError", "toolName": "nope"},
                    "providerMetadata": {"anthropic": {"k": "caller"}}}),
                json!({"type": "tool-call", "toolCallId": "c1", "toolName": "nope",
                    "input": {}, "providerOptions": {"anthropic": {"k": "caller"}}}),
            ),
        ];
        for (returned_call, resent_call) in calls {
            let as_returned = json!([{"role": "assistant", "content": [
                reasoning, response_only[0], text, response_only[1], returned_call,
            ]}]);
            let as_resent = json!({"role": "assistant", "content": [
                {"type": "reasoning", "text": "think", "providerOptions": {"anthropic": {"k": "sig"}}},
                {"type": "text", "text": "Looking.", "providerOptions": {"anthropic": {"k": "t"}}},
                resent_call,
            ]});
            let input = json!([
                {"role": "user", "content": "hi"},
                as_resent.clone(),
            ]);
            let mut in_span = llm_span(Uuid::new_v4(), Uuid::new_v4(), input);
            let dedup = build_input_dedup(&mut in_span, &mut SeenLookup::new(&make_cache()))
                .await
                .unwrap();
            assert_eq!(dedup.hashes[1], content_hash(&as_resent));
            // The prompt is already in the canonical shape.
            assert!(
                !in_span
                    .attributes
                    .raw_attributes
                    .contains_key(SPAN_DEBUG_INPUT_HASH)
            );
            for output in [as_returned, json!([as_resent.clone()])] {
                let mut out_span = llm_output_span(output);
                let out = build_output_dedup(&mut out_span, &mut SeenLookup::new(&make_cache()))
                    .await
                    .unwrap();
                assert_eq!(out.hashes[0], dedup.hashes[1]);
                let stored: Value = serde_json::from_str(&out.contents[&0]).unwrap();
                assert_eq!(stored, as_resent);
            }
        }
    }

    /// Recorded the same way, with a generated file, a reasoning file, and the
    /// results of a provider-run tool (one success, one error).
    #[tokio::test]
    async fn ai_sdk_files_and_provider_results_hash_like_their_next_prompt() {
        let as_returned = json!([{"role": "assistant", "content": [
            {"type": "file", "file": {"base64Data": "aGVsbG8=", "mediaType": "image/png"},
                "providerMetadata": {"anthropic": {"k": "f"}}},
            {"type": "reasoning-file", "file": {"base64Data": "aGVsbG8=", "mediaType": "image/png"}},
            {"type": "tool-call", "toolCallId": "ws1", "toolName": "web_search",
                "input": {"query": "q"}, "providerExecuted": true},
            {"type": "tool-result", "toolCallId": "ws1", "toolName": "web_search",
                "input": {"query": "q"}, "output": [{"url": "u"}], "providerExecuted": true,
                "providerMetadata": {"anthropic": {"k": "r"}}},
            {"type": "tool-error", "toolCallId": "ws2", "toolName": "web_search",
                "input": {"query": "q2"}, "error": {"error": "boom"}, "providerExecuted": true},
            {"type": "tool-result", "toolCallId": "c0", "toolName": "local",
                "input": {}, "output": "ran locally"},
        ]}]);
        let as_resent = json!({"role": "assistant", "content": [
            {"type": "file", "data": {"type": "data", "data": "aGVsbG8="}, "mediaType": "image/png",
                "providerOptions": {"anthropic": {"k": "f"}}},
            {"type": "reasoning-file", "data": {"type": "data", "data": "aGVsbG8="}, "mediaType": "image/png"},
            {"type": "tool-call", "toolCallId": "ws1", "toolName": "web_search",
                "input": {"query": "q"}, "providerExecuted": true},
            {"type": "tool-result", "toolCallId": "ws1", "toolName": "web_search",
                "output": {"type": "json", "value": [{"url": "u"}]},
                "providerOptions": {"anthropic": {"k": "r"}}},
            {"type": "tool-result", "toolCallId": "ws2", "toolName": "web_search",
                "output": {"type": "error-json", "value": {"error": "boom"}}},
        ]});
        let mut in_span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([as_resent.clone()]));
        let dedup = build_input_dedup(&mut in_span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], content_hash(&as_resent));
        assert!(
            !in_span
                .attributes
                .raw_attributes
                .contains_key(SPAN_DEBUG_INPUT_HASH)
        );
        for output in [as_returned, json!([as_resent.clone()])] {
            let mut out_span = llm_output_span(output);
            let out = build_output_dedup(&mut out_span, &mut SeenLookup::new(&make_cache()))
                .await
                .unwrap();
            assert_eq!(out.hashes[0], dedup.hashes[0]);
            let stored: Value = serde_json::from_str(&out.contents[&0]).unwrap();
            assert_eq!(stored, as_resent);
        }
    }

    #[tokio::test]
    async fn ai_sdk_v4_parts_keep_their_fields() {
        // v4 prompts carry tool-call arguments in `args` and Anthropic thinking
        // signatures on the reasoning part; the SDK re-sends both unchanged.
        let msg = json!({"role": "assistant", "content": [
            {"type": "reasoning", "text": "think", "signature": "sig"},
            {"type": "tool-call", "toolCallId": "c1", "toolName": "search", "args": {"q": "x"}},
        ]});
        let mut span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg.clone()]));
        let dedup = build_input_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], content_hash(&msg));
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(SPAN_DEBUG_INPUT_HASH)
        );
    }

    #[tokio::test]
    async fn non_ai_sdk_parts_keep_their_fields() {
        // Anthropic text with citations, and an OTel GenAI reasoning part:
        // no AI SDK marker, so nothing is allowlisted away.
        let msg = json!({"role": "assistant", "content": [
            {"type": "text", "text": "", "citations": [{"url": "u"}]},
            {"type": "reasoning", "content": "think", "signature": "s"},
        ]});
        let mut span = llm_output_span(json!([msg.clone()]));
        let out = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(out.hashes[0], content_hash(&msg));
    }

    /// Claude Code moves the breakpoint to the newest blocks each turn and uses
    /// a different ttl for subagents, so the same turn arrives with different
    /// `cache_control` markers.
    #[tokio::test]
    async fn cache_control_markers_do_not_change_the_hash() {
        let plain = json!({"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t", "content": "ok"},
            {"type": "text", "text": "hi"},
        ]});
        let marked = json!({"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t", "content": "ok",
             "cache_control": {"type": "ephemeral"}},
            {"type": "text", "text": "hi", "cache_control": {"type": "ephemeral", "ttl": "1h"}},
        ]});
        let mut span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([plain.clone(), marked.clone()]),
        );
        let dedup = build_input_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], dedup.hashes[1]);
        assert_eq!(dedup.hashes[0], content_hash(&plain));
        assert!(
            !dedup
                .contents
                .iter()
                .any(|(_, c)| c.contains("cache_control"))
        );
    }

    /// A `cache_control` marker needs a block to sit on, so agents send the same
    /// text as a block while it is cached and as a string once it is not.
    #[tokio::test]
    async fn single_text_block_hashes_like_its_string() {
        let input = json!([
            {"role": "user", "content": "run it on Modal"},
            {"role": "user", "content": [{"type": "text", "text": "run it on Modal"}]},
            {"role": "user", "content": [
                {"type": "text", "text": "run it on Modal", "cache_control": {"type": "ephemeral"}},
            ]},
        ]);
        let mut span = llm_span(Uuid::new_v4(), Uuid::new_v4(), input.clone());
        let dedup = build_input_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes, vec![content_hash(&input[0]); 3]);
        assert_eq!(
            dedup.contents,
            BTreeMap::from([(
                0,
                r#"{"role":"user","content":"run it on Modal"}"#.to_string()
            )])
        );
        assert_eq!(
            span.attributes.raw_attributes[SPAN_DEBUG_INPUT_HASH],
            json!(debug_input_hash(&input))
        );
    }

    #[tokio::test]
    async fn content_without_a_string_form_stays_in_blocks() {
        let messages = json!([
            {"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
            {"role": "user", "content": [{"type": "image", "source": {}}]},
            {"role": "assistant", "content": [{"type": "text", "text": "a", "citations": [{"url": "u"}]}]},
            {"role": "user", "content": []},
            // As a string this one reads as a tool result.
            {"role": "user", "content": [{"type": "text", "text": "[{\"type\":\"tool_result\"}]"}]},
        ]);
        let mut span = llm_span(Uuid::new_v4(), Uuid::new_v4(), messages.clone());
        let dedup = build_input_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        let expected: Vec<_> = messages
            .as_array()
            .unwrap()
            .iter()
            .map(content_hash)
            .collect();
        assert_eq!(dedup.hashes, expected);
        assert_eq!(dedup.roles[4], Role::User as i8);
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(SPAN_DEBUG_INPUT_HASH)
        );
    }

    #[test]
    fn bracketed_text_is_still_unwrapped() {
        for text in ["[Image #1] look", "[1, 2]", "[]"] {
            let mut item = json!({"role": "user", "content": [{"type": "text", "text": text}]});
            normalize_turn(&mut item);
            assert_eq!(item["content"], json!(text));
        }
    }

    #[tokio::test]
    async fn unwrapped_output_positions_are_stamped_for_replay() {
        let mut span = llm_output_span(json!([
            {"role": "assistant", "content": "a"},
            {"role": "assistant", "content": [{"type": "text", "text": "a"}]},
            {"role": "assistant", "content": [{"type": "text", "text": ""}], "tool_calls": [{"id": "c"}]},
        ]));
        let dedup = build_output_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], dedup.hashes[1]);
        assert_eq!(
            dedup.contents[&2],
            r#"{"role":"assistant","tool_calls":[{"id":"c"}]}"#
        );
        assert_eq!(
            span.attributes.raw_attributes[SPAN_DEBUG_OUTPUT_TEXT_BLOCKS],
            json!([1, 2])
        );
    }

    #[tokio::test]
    async fn untouched_inputs_get_no_debug_stamp_and_other_callers_stay() {
        // A programmatic caller is information, not a serialisation default.
        let msg = json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "t", "caller": {"type": "code_execution_20250825", "tool_id": "x"}},
        ]});
        let mut span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([msg.clone(), {"type": "tool_use", "id": "t"}]),
        );
        let dedup = build_input_dedup(&mut span, &mut SeenLookup::new(&make_cache()))
            .await
            .unwrap();
        assert_eq!(dedup.hashes[0], content_hash(&msg));
        assert_eq!(dedup.roles, vec![Role::Assistant as i8, Role::Other as i8]);
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(SPAN_DEBUG_INPUT_HASH)
        );
    }

    #[tokio::test]
    async fn first_occurrence_is_trace_new_and_storage_miss() {
        let span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([{"role": "user", "content": "hi"}]),
        );
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&make_cache()),
            false,
        )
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
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&cache),
            false,
        )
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
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&cache),
            false,
        )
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
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&cache),
            false,
        )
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
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&cache),
            false,
        )
        .await
        .unwrap();
        assert!(dedup.trace_new_indices.is_empty());
        assert_eq!(dedup.storage_miss_indices, vec![0]);
        assert!(dedup.contents[&0].contains("\"hi\""));

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], false, &mut shared);
        assert_eq!(shared.rows().len(), 1);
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
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&cache),
            false,
        )
        .await
        .unwrap();

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], false, &mut shared);
        assert!(shared.rows().is_empty(), "storage hit — nothing to insert");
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

    #[test]
    fn batch_inserts_storage_miss_under_span_group_once() {
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let msg = json!({"role": "user", "content": "hi"});
        let dedup = MessageDedup {
            hashes: vec![content_hash(&msg)],
            roles: vec![Role::User as i8],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![0],
            contents: BTreeMap::from([(0, msg.to_string())]),
            size_bytes: 0,
        };
        let a = llm_span(project_id, trace_id, json!([msg]));
        let b = a.clone();

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(
            &[&a, &b],
            &[Some(dedup.clone()), Some(dedup)],
            false,
            &mut shared,
        );
        assert_eq!(shared.rows().len(), 1);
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
            roles: vec![Role::User as i8],
            trace_new_indices: vec![0],
            storage_miss_indices: vec![0],
            contents: BTreeMap::new(),
            size_bytes: 0,
        };
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg]));

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], false, &mut shared);
        assert!(shared.rows().is_empty());
        assert_eq!(batch.span_hashes[0].len(), 1);
        assert!(batch.span_new_indices[0].is_empty());
        assert!(batch.span_trace_new_contents[0].is_empty());
    }

    #[tokio::test]
    async fn roles_are_aligned_with_hashes() {
        let span = llm_span(
            Uuid::new_v4(),
            Uuid::new_v4(),
            json!([
                {"role": "system", "content": "s"},
                {"role": "user", "content": "u"},
                {"role": "assistant", "content": [{"type": "tool_use", "id": "t"}]},
                {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t"}]},
                {"role": "user", "content": "u"},
            ]),
        );
        let dedup = build_message_dedup(
            &span,
            span.input.as_ref(),
            &mut SeenLookup::new(&make_cache()),
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            dedup.roles,
            [
                Role::System,
                Role::User,
                Role::Assistant,
                Role::Tool,
                Role::User
            ]
            .map(|r| r as i8)
        );
        // The repeated user message is one hash, stored once, from position 1.
        assert_eq!(dedup.storage_miss_indices, vec![0, 1, 2, 3]);
    }

    #[test]
    fn batch_records_where_each_row_first_appeared() {
        let project_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let user = json!({"role": "user", "content": "hi"});
        let answer = json!({"role": "assistant", "content": "hello"});
        let mut first = llm_span(project_id, trace_id, json!([user]));
        first.span_id = Uuid::new_v4();
        let mut second = llm_span(project_id, trace_id, json!([user, answer]));
        second.span_id = Uuid::new_v4();
        second.start_time = first.start_time + chrono::Duration::seconds(1);

        let verdict = |items: &[&Value], roles: Vec<i8>| MessageDedup {
            hashes: items.iter().map(|m| content_hash(m)).collect(),
            roles,
            trace_new_indices: Vec::new(),
            storage_miss_indices: (0..items.len() as u16).collect(),
            contents: items
                .iter()
                .enumerate()
                .map(|(i, m)| (i as u16, m.to_string()))
                .collect(),
            size_bytes: 0,
        };
        let user_role = Role::User as i8;
        let assistant_role = Role::Assistant as i8;

        // The later span comes first in the batch; the earlier one still wins.
        let mut shared = SharedContentBatch::default();
        let input = MessageBatch::build(
            &[&second, &first],
            &[
                Some(verdict(&[&user, &answer], vec![user_role, assistant_role])),
                Some(verdict(&[&user], vec![user_role])),
            ],
            false,
            &mut shared,
        );
        assert_eq!(
            input.span_roles,
            vec![vec![user_role, assistant_role], vec![user_role]]
        );

        let rows = shared.trajectory_rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].content_hash, content_hash(&user));
        assert_eq!(rows[0].span_id, first.span_id);
        assert_eq!(rows[0].role, user_role);
        assert_eq!(rows[0].session_id, trace_id.to_string());
        assert_eq!(rows[1].span_id, second.span_id);
        assert_eq!(rows[1].position, 1);
        assert_eq!(rows[1].role, assistant_role);
        assert!(!rows[1].is_output);

        let mut shared = SharedContentBatch::default();
        MessageBatch::build(
            &[&first],
            &[Some(verdict(&[&answer], vec![assistant_role]))],
            true,
            &mut shared,
        );
        assert!(shared.trajectory_rows()[0].is_output);
    }

    #[test]
    fn unknown_roles_from_the_wire_become_other() {
        let msg = json!({"role": "user", "content": "hi"});
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg]));
        let dedup = MessageDedup {
            hashes: vec![content_hash(&msg)],
            roles: vec![9],
            trace_new_indices: vec![],
            storage_miss_indices: vec![0],
            contents: BTreeMap::from([(0, msg.to_string())]),
            size_bytes: 0,
        };

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], false, &mut shared);
        assert_eq!(batch.span_roles[0], vec![Role::Other as i8]);
        assert_eq!(shared.trajectory_rows()[0].role, Role::Other as i8);
    }

    #[test]
    fn misaligned_roles_are_dropped() {
        let msg = json!({"role": "user", "content": "hi"});
        let span = llm_span(Uuid::new_v4(), Uuid::new_v4(), json!([msg]));
        let dedup = MessageDedup {
            hashes: vec![content_hash(&msg)],
            roles: vec![Role::User as i8, Role::User as i8],
            trace_new_indices: vec![],
            storage_miss_indices: vec![0],
            contents: BTreeMap::from([(0, msg.to_string())]),
            size_bytes: 0,
        };

        let mut shared = SharedContentBatch::default();
        let batch = MessageBatch::build(&[&span], &[Some(dedup)], false, &mut shared);
        assert!(batch.span_roles[0].is_empty());
        assert_eq!(shared.trajectory_rows()[0].role, Role::Other as i8);
    }
}

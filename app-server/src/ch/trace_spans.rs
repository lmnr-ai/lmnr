use std::collections::HashMap;

use clickhouse::Row;
use clickhouse::insert::Insert;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    db::spans::Span,
    traces::span_attributes::{
        AI_RESPONSE_FINISH_REASON, AI_TOOL_CALL_ID, AI_TOOL_CALL_NAME,
        GEN_AI_RESPONSE_FINISH_REASON, GEN_AI_RESPONSE_FINISH_REASONS, GEN_AI_TOOL_CALL_ID,
        GEN_AI_TOOL_NAME, SPAN_AGENT_HASH, SPAN_PROMPT_HASH,
    },
    utils::json_value_to_string,
};

use super::{
    ClickhouseInsertable, DataPlaneBatch, SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS, Table,
    spans::CHSpan,
    utils::{hash_uuid_map, uuid_vec},
};

/// `trace_spans.status` (`Enum8('success' = 0, 'error' = 1)`).
pub const STATUS_ERROR: i8 = 1;
pub const STATUS_SUCCESS: i8 = 0;

/// One `trace_spans` row (`crate::ch::trace_tables`). Inserted by field name, so
/// `model` (a DEFAULT expression over the two model columns) and `created_at`
/// (the replacing version) are filled by ClickHouse.
#[derive(Row, Serialize, Deserialize, Debug, Clone)]
pub struct CHTraceSpan {
    #[serde(with = "clickhouse::serde::uuid")]
    pub project_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub trace_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub parent_span_id: Uuid,
    pub start_time: i64,
    pub end_time: i64,
    pub name: String,
    /// `Enum8`, the wire values of `Into<u8> for SpanType`.
    pub span_type: i8,
    pub status: i8,
    pub session_id: String,
    pub request_model: String,
    pub response_model: String,
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub reasoning_tokens: u64,
    pub input_cost: f64,
    pub output_cost: f64,
    pub total_cost: f64,
    pub path: Vec<String>,
    #[serde(with = "uuid_vec")]
    pub ids_path: Vec<Uuid>,
    pub tags: Vec<String>,
    pub prompt_hash: String,
    pub agent_hash: String,
    pub has_browser_session: bool,
    pub tool_name: String,
    pub tool_call_id: String,
    pub has_exception: bool,
    pub finish_reason: String,
    pub attributes: String,
    pub events: Vec<(i64, String, String)>,
    pub input_message_hashes: Vec<[u8; 32]>,
    pub input_message_roles: Vec<i8>,
    pub output_message_hashes: Vec<[u8; 32]>,
    pub input_new_message_indices: Vec<u16>,
    pub output_new_message_indices: Vec<u16>,
    pub tool_definitions_hash: [u8; 32],
    #[serde(with = "hash_uuid_map")]
    pub foreign_refs: Vec<([u8; 32], Uuid)>,
    pub input: String,
    pub output: String,
    pub input_offloaded: bool,
    pub output_offloaded: bool,
    pub input_masks: Vec<(u32, u32, String)>,
    pub output_masks: Vec<(u32, u32, String)>,
    pub pii_checked: bool,
    pub size_bytes: u64,
    pub original_size_bytes: u64,
}

impl CHTraceSpan {
    /// The `spans` row as written (dedup'd, redacted, offloaded), plus the
    /// columns promoted from the span's attributes. `foreign_refs` maps hashes
    /// this row references to the earlier trace whose `trace_content` holds them.
    pub fn from_ch_span(ch: &CHSpan, span: &Span, foreign_refs: Vec<([u8; 32], Uuid)>) -> Self {
        let attrs = &span.attributes.raw_attributes;
        Self {
            project_id: ch.project_id,
            trace_id: ch.trace_id,
            span_id: ch.span_id,
            parent_span_id: ch.parent_span_id,
            start_time: ch.start_time,
            end_time: ch.end_time,
            name: ch.name.clone(),
            span_type: ch.span_type as i8,
            status: if ch.status == "error" {
                STATUS_ERROR
            } else {
                STATUS_SUCCESS
            },
            session_id: ch.session_id.clone(),
            request_model: ch.request_model.clone(),
            response_model: ch.response_model.clone(),
            provider: ch.provider.clone(),
            input_tokens: ch.input_tokens.max(0) as u64,
            output_tokens: ch.output_tokens.max(0) as u64,
            total_tokens: ch.total_tokens.max(0) as u64,
            cache_read_input_tokens: ch.cache_read_input_tokens,
            cache_creation_input_tokens: ch.cache_creation_input_tokens,
            reasoning_tokens: ch.reasoning_tokens,
            input_cost: ch.input_cost,
            output_cost: ch.output_cost,
            total_cost: ch.total_cost,
            path: span.attributes.path().unwrap_or_default(),
            ids_path: span
                .attributes
                .ids_path()
                .unwrap_or_default()
                .iter()
                .filter_map(|id| Uuid::parse_str(id).ok())
                .collect(),
            tags: ch.tags_array.clone(),
            prompt_hash: string_attribute(attrs.get(SPAN_PROMPT_HASH)),
            agent_hash: string_attribute(attrs.get(SPAN_AGENT_HASH)),
            has_browser_session: span.attributes.has_browser_session().unwrap_or(false),
            tool_name: string_attribute(
                attrs
                    .get(GEN_AI_TOOL_NAME)
                    .or_else(|| attrs.get(AI_TOOL_CALL_NAME)),
            ),
            tool_call_id: attrs
                .get(GEN_AI_TOOL_CALL_ID)
                .or_else(|| attrs.get(AI_TOOL_CALL_ID))
                .map(json_value_to_string)
                .unwrap_or_default(),
            has_exception: span.events.iter().any(|e| e.name == "exception"),
            finish_reason: finish_reason(attrs),
            attributes: ch.attributes.clone(),
            events: ch.events.clone(),
            input_message_hashes: ch.input_message_hashes.clone(),
            input_message_roles: ch.input_message_roles.clone(),
            output_message_hashes: ch.output_message_hashes.clone(),
            input_new_message_indices: ch.input_new_message_indices.clone(),
            output_new_message_indices: ch.output_new_message_indices.clone(),
            tool_definitions_hash: ch.tool_definitions_hash,
            foreign_refs,
            input: ch.input.clone(),
            output: ch.output.clone(),
            input_offloaded: ch.input_offloaded,
            output_offloaded: ch.output_offloaded,
            input_masks: ch.input_masks.clone(),
            output_masks: ch.output_masks.clone(),
            pii_checked: ch.pii_checked,
            size_bytes: ch.size_bytes,
            original_size_bytes: ch.original_size_bytes,
        }
    }
}

/// A string attribute's value; empty when absent or not a string.
fn string_attribute(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_default()
}

/// The provider's finish reason, from the first key that carries one: the AI
/// SDK's, the GenAI singular, then the first of the GenAI array.
fn finish_reason(attrs: &HashMap<String, Value>) -> String {
    let single = attrs
        .get(AI_RESPONSE_FINISH_REASON)
        .or_else(|| attrs.get(GEN_AI_RESPONSE_FINISH_REASON))
        .and_then(Value::as_str);
    let first_of_many = || {
        attrs
            .get(GEN_AI_RESPONSE_FINISH_REASONS)
            .and_then(Value::as_array)
            .and_then(|reasons| reasons.first())
            .and_then(Value::as_str)
    };
    single
        .or_else(first_of_many)
        .unwrap_or_default()
        .to_string()
}

impl ClickhouseInsertable for CHTraceSpan {
    const TABLE: Table = Table::TraceSpans;

    fn configure_insert(insert: Insert<Self>) -> Insert<Self> {
        insert.with_setting(
            "async_insert_busy_timeout_max_ms",
            SPANS_CH_ASYNC_INSERT_BUSY_TIMEOUT_MAX_MS.as_str(),
        )
    }

    fn to_data_plane_batch(items: Vec<Self>) -> DataPlaneBatch {
        DataPlaneBatch::TraceSpans(items)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn finish_reason_prefers_the_single_keys() {
        let attrs = HashMap::from([
            (
                GEN_AI_RESPONSE_FINISH_REASONS.to_string(),
                json!(["length"]),
            ),
            (GEN_AI_RESPONSE_FINISH_REASON.to_string(), json!("stop")),
        ]);
        assert_eq!(finish_reason(&attrs), "stop");

        let attrs = HashMap::from([(
            GEN_AI_RESPONSE_FINISH_REASONS.to_string(),
            json!(["length"]),
        )]);
        assert_eq!(finish_reason(&attrs), "length");
        assert_eq!(finish_reason(&HashMap::new()), "");
    }
}

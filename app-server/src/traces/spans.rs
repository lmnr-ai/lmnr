use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use anyhow::Result;
use chrono::{TimeZone, Utc};
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    db::{
        events::Event,
        spans::{Span, SpanType},
        trace::TraceType,
        utils::span_id_to_uuid,
    },
    language_model::{
        ChatMessage, ChatMessageContent, ChatMessageContentPart, ChatMessageText,
        ChatMessageToolCall, content_parts_from_instrumentation,
    },
    opentelemetry_proto::opentelemetry_proto_trace_v1::Span as OtelSpan,
    traces::{
        span_attributes::{GEN_AI_CACHE_READ_INPUT_TOKENS, GEN_AI_CACHE_WRITE_INPUT_TOKENS},
        utils::{convert_any_value_to_json_value, serialize_indexmap},
    },
    utils::{estimate_json_size, json_value_to_string},
};

use super::{
    openrouter,
    span_attributes::{
        AISDK_MODEL_ID, AISDK_MODEL_PROVIDER, ASSOCIATION_PROPERTIES_PREFIX, GEN_AI_AGENT_NAME,
        GEN_AI_COMPLETION_TOKENS, GEN_AI_INPUT_COST, GEN_AI_INPUT_MESSAGES, GEN_AI_INPUT_TOKENS,
        GEN_AI_MEMORY_QUERY_TEXT, GEN_AI_MEMORY_RECORDS, GEN_AI_OPERATION_NAME, GEN_AI_OUTPUT_COST,
        GEN_AI_OUTPUT_MESSAGES, GEN_AI_OUTPUT_TOKENS, GEN_AI_PROMPT_TOKENS, GEN_AI_PROVIDER_NAME,
        GEN_AI_REQUEST_MODEL, GEN_AI_RESPONSE_MODEL, GEN_AI_RETRIEVAL_DOCUMENTS,
        GEN_AI_RETRIEVAL_QUERY_TEXT, GEN_AI_SYSTEM, GEN_AI_SYSTEM_INSTRUCTIONS,
        GEN_AI_TOOL_CALL_ARGUMENTS, GEN_AI_TOOL_CALL_RESULT, GEN_AI_TOOL_NAME, GEN_AI_TOTAL_COST,
        GEN_AI_USAGE_AUDIO_INPUT_TOKENS, GEN_AI_USAGE_AUDIO_INPUT_TOKENS_DOTTED,
        GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS, GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS_DOTTED,
        GEN_AI_USAGE_CACHE_CREATION_INPUT_TOKENS_DOTTED,
        GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS_DOTTED, GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS_DOTTED,
        GEN_AI_USAGE_COST_CURRENCY, GEN_AI_USAGE_DETAILS_CACHE_READ_TOKENS,
        GEN_AI_USAGE_DETAILS_CACHE_WRITE_TOKENS, GEN_AI_USAGE_INPUT_TOKENS_CACHED,
        GEN_AI_USAGE_OUTPUT_TOKENS_REASONING, GEN_AI_USAGE_REASONING_OUTPUT_TOKENS_DOTTED,
        GEN_AI_USAGE_REASONING_TOKENS, GEN_AI_USAGE_TOTAL_COST, SESSION_ID, SPAN_IDS_PATH,
        SPAN_PATH, SPAN_RELEASE, SPAN_TYPE, TRACE_NAME, USER_ID,
    },
    utils::skip_span_name,
};

/// Known operation prefixes used to namespace AI SDK span attributes.
const AISDK_OPERATION_PREFIXES: &[&str] = &[
    // Mastra prefixes with operation name instead of `ai`
    "stream",
    "generateText",
    "streamText",
    "generateObject",
    "streamObject",
];

/// `ai.operationId` of the AI SDK (< v7) spans that wrap each `.doGenerate` /
/// `.doStream` LLM span.
const AISDK_WRAPPER_OPERATION_IDS: &[&str] = &[
    "ai.generateText",
    "ai.streamText",
    "ai.generateObject",
    "ai.streamObject",
];

/// Prompt and response attributes that AI SDK wrapper spans repeat from their LLM child.
const AISDK_WRAPPER_CONTENT_ATTRIBUTES: &[&str] = &[
    "ai.prompt",
    "ai.response.text",
    "ai.response.reasoning",
    "ai.response.toolCalls",
    "ai.response.object",
];

/// Present on every span an openinference instrumentation records.
const OPENINFERENCE_SPAN_KIND: &str = "openinference.span.kind";

/// The GenAI messages attribute that openinference's GenAI semconv option derives from
/// each family of flattened `llm.*_messages.N.message.*` keys.
const OPENINFERENCE_MESSAGE_ATTRIBUTE_PREFIXES: &[(&str, &str)] = &[
    (GEN_AI_INPUT_MESSAGES, "llm.input_messages."),
    (GEN_AI_OUTPUT_MESSAGES, "llm.output_messages."),
];

const INPUT_ATTRIBUTE_NAME: &str = "lmnr.span.input";
const OUTPUT_ATTRIBUTE_NAME: &str = "lmnr.span.output";
/// If this attribute is set to true, the parent span will be overridden with
/// null. We hackily use this when we wrap a span in a NonRecordingSpan that
/// is not sent to the backend – this is done to overwrite trace IDs for spans.
const OVERRIDE_PARENT_SPAN_ATTRIBUTE_NAME: &str = "lmnr.internal.override_parent_span";
const TRACING_LEVEL_ATTRIBUTE_NAME: &str = "lmnr.internal.tracing_level";

const HAS_BROWSER_SESSION_ATTRIBUTE_NAME: &str = "lmnr.internal.has_browser_session";
/// Matches the SDK's cap on `lmnr.span.release`.
const MAX_RELEASE_CHARS: usize = 128;

static GEN_AI_CONTENT_OR_ROLE_ATTRIBUTE_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"gen_ai\.(prompt|completion)\.\d+\.(content|role)").unwrap());

static LEGACY_LITELLM_CONTENT_OR_ROLE_ATTRIBUTE_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"SpanAttributes\.LLM_(PROMPTS|COMPLETIONS)\.\d+\.(content|role)").unwrap()
});

static GEN_AI_PROMPT_ATTRIBUTE_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^gen_ai\.prompt\.(\d+)").unwrap());

static GEN_AI_COMPLETION_ATTRIBUTE_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^gen_ai\.completion\.(\d+)").unwrap());

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TracingLevel {
    Off,
    MetaOnly,
}

#[derive(Copy, Clone)]
pub struct InputTokens {
    pub regular_input_tokens: i64,
    pub cache_write_tokens: i64,
    pub cache_read_tokens: i64,
}

impl InputTokens {
    pub fn total(&self) -> i64 {
        self.regular_input_tokens + self.cache_write_tokens + self.cache_read_tokens
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct SpanAttributes {
    pub raw_attributes: HashMap<String, Value>,
}

impl SpanAttributes {
    pub fn new(attributes: HashMap<String, Value>) -> Self {
        Self {
            raw_attributes: attributes,
        }
    }

    pub fn string_attr(&self, key: &str) -> Option<String> {
        match self.raw_attributes.get(key) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn int_attr(&self, key: &str) -> Option<i64> {
        match self.raw_attributes.get(key) {
            Some(Value::Number(n)) => n.as_i64(),
            _ => None,
        }
    }

    pub fn bool_attr(&self, key: &str) -> Option<bool> {
        match self.raw_attributes.get(key) {
            Some(Value::Bool(b)) => Some(*b),
            Some(Value::String(s)) => match s.to_lowercase().as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn to_value(&self) -> Value {
        Value::Object(
            self.raw_attributes
                .iter()
                .filter_map(|(k, v)| {
                    if should_keep_attribute(&k) {
                        Some((k.clone(), v.clone()))
                    } else {
                        None
                    }
                })
                .collect::<serde_json::Map<String, Value>>(),
        )
    }

    pub fn to_string(&self) -> String {
        json_value_to_string(&self.to_value())
    }

    pub fn session_id(&self) -> Option<String> {
        let session_id_val = self
            .raw_attributes
            .get(&format!("{ASSOCIATION_PROPERTIES_PREFIX}.session_id"))
            .or(self.raw_attributes.get("ai.telemetry.metadata.session_id"))
            .or(self.raw_attributes.get("ai.telemetry.metadata.sessionId"))
            .or(self.raw_attributes.get(SESSION_ID));
        match session_id_val {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn user_id(&self) -> Option<String> {
        let user_id_val = self
            .raw_attributes
            .get(&format!("{ASSOCIATION_PROPERTIES_PREFIX}.user_id"))
            .or(self.raw_attributes.get("ai.telemetry.metadata.userId"))
            .or(self.raw_attributes.get("ai.telemetry.metadata.user_id"))
            .or(self.raw_attributes.get(USER_ID));
        match user_id_val {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// Explicit trace name, independent of the root span's name.
    pub fn trace_name(&self) -> Option<String> {
        self.string_attr(TRACE_NAME).filter(|name| !name.is_empty())
    }

    /// Release of the emitting code. A full 40-hex git SHA is cut to its
    /// lowercase 7-char short form, so full and short SHAs of the same
    /// commit are one release.
    pub fn release(&self) -> Option<String> {
        let release = self.string_attr(SPAN_RELEASE)?;
        let release = release.trim();
        if release.is_empty() {
            return None;
        }
        if release.len() == 40 && release.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(release[..7].to_ascii_lowercase());
        }
        Some(release.chars().take(MAX_RELEASE_CHARS).collect())
    }

    pub fn trace_type(&self) -> Option<TraceType> {
        self.raw_attributes
            .get(format!("{ASSOCIATION_PROPERTIES_PREFIX}.trace_type").as_str())
            .and_then(|s| serde_json::from_value(s.clone()).ok())
    }

    /// Normalize newer operation-prefixed attributes to standard `gen_ai.*` and `ai.*` keys so the existing extraction pipeline picks them up.
    pub fn normalize_aisdk_attributes(&mut self) {
        if let Some(model_id) = self.raw_attributes.get(AISDK_MODEL_ID).cloned() {
            self.insert_if_absent(GEN_AI_REQUEST_MODEL, model_id.clone());
            self.insert_if_absent("ai.model.id", model_id);
        }

        if let Some(provider) = self.raw_attributes.get(AISDK_MODEL_PROVIDER).cloned() {
            self.insert_if_absent("ai.model.provider", provider.clone());
        }
        // first normalize cached tokens for AI SDK
        self.normalize_if_absent("ai.usage.cachedInputTokens", GEN_AI_CACHE_READ_INPUT_TOKENS);
        self.normalize_if_absent(
            "ai.usage.inputTokenDetails.cacheReadTokens",
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            "ai.usage.inputTokenDetails.cacheWriteTokens",
            GEN_AI_CACHE_WRITE_INPUT_TOKENS,
        );
        self.normalize_if_absent("ai.usage.inputTokens", GEN_AI_INPUT_TOKENS);
        self.normalize_if_absent("ai.usage.outputTokens", GEN_AI_OUTPUT_TOKENS);

        //
        // Normalize spec-aligned OTel GenAI dotted form and pydantic_ai's
        // `gen_ai.usage.details.*` form into the legacy underscore keys. The
        // frontend (and ClickHouse aggregations) query the legacy keys directly
        // off the stored attributes, so this rewrite is what makes cache tokens
        // from these instrumentations show up in the UI.
        self.normalize_if_absent(
            GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS_DOTTED,
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_CACHE_CREATION_INPUT_TOKENS_DOTTED,
            GEN_AI_CACHE_WRITE_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS_DOTTED,
            GEN_AI_CACHE_WRITE_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_REASONING_OUTPUT_TOKENS_DOTTED,
            GEN_AI_USAGE_REASONING_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_AUDIO_INPUT_TOKENS_DOTTED,
            GEN_AI_USAGE_AUDIO_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS_DOTTED,
            GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_DETAILS_CACHE_READ_TOKENS,
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_DETAILS_CACHE_WRITE_TOKENS,
            GEN_AI_CACHE_WRITE_INPUT_TOKENS,
        );
        // OpenRouter Broadcast's breakdown keys, same subset-of-the-total semantics.
        self.normalize_if_absent(
            GEN_AI_USAGE_INPUT_TOKENS_CACHED,
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            GEN_AI_USAGE_OUTPUT_TOKENS_REASONING,
            GEN_AI_USAGE_REASONING_TOKENS,
        );

        let Some(prefix) = self.detect_aisdk_operation_prefix() else {
            return;
        };

        // Usage attributes
        self.normalize_if_absent(&format!("{prefix}.usage.inputTokens"), GEN_AI_INPUT_TOKENS);
        self.normalize_if_absent(
            &format!("{prefix}.usage.outputTokens"),
            GEN_AI_OUTPUT_TOKENS,
        );
        self.normalize_if_absent(
            &format!("{prefix}.usage.cachedInputTokens"),
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            &format!("{prefix}.usage.inputTokenDetails.cacheReadTokens"),
            GEN_AI_CACHE_READ_INPUT_TOKENS,
        );
        self.normalize_if_absent(
            &format!("{prefix}.usage.inputTokenDetails.cacheWriteTokens"),
            GEN_AI_CACHE_WRITE_INPUT_TOKENS,
        );

        self.normalize_if_absent(&format!("{prefix}.prompt.messages"), "ai.prompt.messages");
        self.normalize_if_absent(&format!("{prefix}.response.text"), "ai.response.text");
        self.normalize_if_absent(
            &format!("{prefix}.response.toolCalls"),
            "ai.response.toolCalls",
        );
        self.normalize_if_absent(&format!("{prefix}.response.object"), "ai.response.object");
    }

    fn detect_aisdk_operation_prefix(&self) -> Option<&'static str> {
        for prefix in AISDK_OPERATION_PREFIXES {
            if self
                .raw_attributes
                .contains_key(&format!("{prefix}.usage.inputTokens"))
                || self
                    .raw_attributes
                    .contains_key(&format!("{prefix}.usage.outputTokens"))
                || self
                    .raw_attributes
                    .contains_key(&format!("{prefix}.prompt.messages"))
                || self
                    .raw_attributes
                    .contains_key(&format!("{prefix}.response.text"))
                || self
                    .raw_attributes
                    .contains_key(&format!("{prefix}.response.toolCalls"))
                || self
                    .raw_attributes
                    .contains_key(&format!("{prefix}.response.object"))
            {
                return Some(prefix);
            }
        }
        None
    }

    /// Copy a value from `source_key` to `target_key` if source exists and target does not.
    fn normalize_if_absent(&mut self, source_key: &str, target_key: &str) {
        if !self.raw_attributes.contains_key(target_key) {
            if let Some(value) = self.raw_attributes.get(source_key).cloned() {
                self.raw_attributes.insert(target_key.to_string(), value);
            }
        }
    }

    /// Insert a value only if the key does not already exist.
    fn insert_if_absent(&mut self, key: &str, value: Value) {
        if !self.raw_attributes.contains_key(key) {
            self.raw_attributes.insert(key.to_string(), value);
        }
    }

    pub fn input_tokens(&mut self) -> InputTokens {
        let total_input_tokens =
            if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_INPUT_TOKENS) {
                n.as_i64().unwrap_or(0)
            } else if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_PROMPT_TOKENS) {
                // updating to the new convention
                let n = n.as_i64().unwrap_or(0);
                self.raw_attributes
                    .insert(GEN_AI_INPUT_TOKENS.to_string(), json!(n));
                n
            } else {
                0
            };

        // Cache token aliases (OTel dotted form, pydantic_ai `details.*` form,
        // AI SDK variants) are rewritten into these legacy keys by
        // `normalize_aisdk_attributes`, which runs in `parse_and_enrich_attributes`
        // before any caller reaches this function. Keep this read simple.
        let cache_write_tokens = self.int_attr(GEN_AI_CACHE_WRITE_INPUT_TOKENS).unwrap_or(0);
        let cache_read_tokens = self.int_attr(GEN_AI_CACHE_READ_INPUT_TOKENS).unwrap_or(0);

        let regular_input_tokens =
            (total_input_tokens - (cache_write_tokens + cache_read_tokens)).max(0);

        InputTokens {
            regular_input_tokens,
            cache_write_tokens,
            cache_read_tokens,
        }
    }

    pub fn output_tokens(&mut self) -> i64 {
        if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_OUTPUT_TOKENS) {
            n.as_i64().unwrap_or(0)
        } else if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_COMPLETION_TOKENS) {
            // updating to the new convention
            let n = n.as_i64().unwrap_or(0);
            self.raw_attributes
                .insert(GEN_AI_OUTPUT_TOKENS.to_string(), json!(n));
            n
        } else {
            0
        }
    }

    pub fn input_cost(&mut self) -> Option<f64> {
        if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_INPUT_COST) {
            n.as_f64()
        } else {
            None
        }
    }

    pub fn output_cost(&mut self) -> Option<f64> {
        if let Some(Value::Number(n)) = self.raw_attributes.get(GEN_AI_OUTPUT_COST) {
            n.as_f64()
        } else {
            None
        }
    }

    /// Currency the emitter reported for its own cost values, as an uppercase ISO 4217 code.
    /// `None` when the attribute is missing or is not a three-letter code.
    pub fn cost_currency(&self) -> Option<String> {
        self.string_attr(GEN_AI_USAGE_COST_CURRENCY)
            .map(|currency| currency.trim().to_ascii_uppercase())
            .filter(|currency| {
                currency.len() == 3 && currency.chars().all(|c| c.is_ascii_uppercase())
            })
    }

    pub fn total_cost(&mut self) -> Option<f64> {
        match self
            .raw_attributes
            .get(GEN_AI_TOTAL_COST)
            .or(self.raw_attributes.get(GEN_AI_USAGE_TOTAL_COST))
        {
            Some(Value::Number(n)) => n.as_f64(),
            _ => None,
        }
    }

    pub fn request_model(&self) -> Option<String> {
        match self.raw_attributes.get(GEN_AI_REQUEST_MODEL) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn response_model(&self) -> Option<String> {
        match self.raw_attributes.get(GEN_AI_RESPONSE_MODEL) {
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn provider_name(&self) -> Option<String> {
        let name = if let Some(Value::String(provider)) = self.raw_attributes.get(GEN_AI_SYSTEM) {
            // handling the cases when provider is sent like "anthropic.messages"
            provider.split('.').next().map(String::from)
        } else if let Some(Value::String(provider)) = self.raw_attributes.get(GEN_AI_PROVIDER_NAME)
        {
            Some(semconv_provider_to_cost_provider(provider).to_string())
        } else {
            None
        };

        name.map(|name| name.to_lowercase().trim().to_string())
    }

    pub fn span_type(&self) -> SpanType {
        if let Some(span_type) = self.raw_attributes.get(SPAN_TYPE) {
            return serde_json::from_value::<SpanType>(span_type.clone()).unwrap_or_default();
        }

        // OpenRouter Broadcast types its own spans, so trust that over the inference below.
        if openrouter::is_non_generation_span(self) {
            return SpanType::Default;
        }

        // OTel GenAI semantic conventions — use `gen_ai.operation.name` as the authoritative
        // signal when present (emitted by pydantic_ai v5 and other spec-compliant libraries).
        if let Some(Value::String(op)) = self.raw_attributes.get(GEN_AI_OPERATION_NAME) {
            match op.as_str() {
                "chat" | "text_completion" | "embeddings" | "generate_content" => {
                    return SpanType::LLM;
                }
                "execute_tool" => return SpanType::Tool,
                // `invoke_agent` stays Default — agent runs are containers whose children carry
                // the LLM/tool content.
                "invoke_agent" => return SpanType::Default,
                _ => {}
            }
        }

        // Some OTel GenAI emitters (e.g. pydantic_ai's tool spans) omit `gen_ai.operation.name`
        // but include `gen_ai.tool.call.*` attributes. Infer Tool type from those.
        if self.raw_attributes.contains_key(GEN_AI_TOOL_CALL_ARGUMENTS)
            || self.raw_attributes.contains_key(GEN_AI_TOOL_CALL_RESULT)
        {
            return SpanType::Tool;
        }

        // quick hack until we figure how to set span type on auto-instrumentation
        if self.raw_attributes.contains_key(GEN_AI_SYSTEM)
            || self.raw_attributes.contains_key(GEN_AI_REQUEST_MODEL)
            || self.raw_attributes.contains_key(GEN_AI_RESPONSE_MODEL)
        {
            SpanType::LLM
        } else {
            SpanType::Default
        }
    }

    pub fn path(&self) -> Option<Vec<String>> {
        let raw_path = self.raw_path();
        raw_path.map(|path| {
            path.into_iter()
                .filter(|name| !skip_span_name(name))
                .collect()
        })
    }

    fn raw_path(&self) -> Option<Vec<String>> {
        match self.raw_attributes.get(SPAN_PATH) {
            Some(Value::Array(arr)) => Some(arr.iter().map(|v| json_value_to_string(v)).collect()),
            Some(Value::String(s)) => Some(vec![s.clone()]),
            _ => None,
        }
    }

    pub fn flat_path(&self) -> Option<String> {
        self.path().map(|path| path.join("."))
    }

    pub fn ids_path(&self) -> Option<Vec<String>> {
        let attributes_ids_path = match self.raw_attributes.get(SPAN_IDS_PATH) {
            Some(Value::Array(arr)) => Some(
                arr.iter()
                    .map(|v| json_value_to_string(v))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };

        attributes_ids_path.map(|ids_path| {
            let path = self.raw_path();
            if let Some(path) = path {
                ids_path
                    .into_iter()
                    .zip(path.into_iter())
                    .filter_map(|(id, name)| {
                        if skip_span_name(&name) {
                            None
                        } else {
                            Some(id)
                        }
                    })
                    .collect()
            } else {
                ids_path
            }
        })
    }

    pub fn set_usage(&mut self, usage: &SpanUsage) {
        self.raw_attributes
            .insert(GEN_AI_INPUT_TOKENS.to_string(), json!(usage.input_tokens));
        self.raw_attributes
            .insert(GEN_AI_OUTPUT_TOKENS.to_string(), json!(usage.output_tokens));
        self.raw_attributes.insert(
            "llm.usage.total_tokens".to_string(),
            json!(usage.total_tokens),
        );
        self.raw_attributes
            .insert(GEN_AI_TOTAL_COST.to_string(), json!(usage.total_cost));
        self.raw_attributes
            .insert(GEN_AI_INPUT_COST.to_string(), json!(usage.input_cost));
        self.raw_attributes
            .insert(GEN_AI_OUTPUT_COST.to_string(), json!(usage.output_cost));
        self.raw_attributes.insert(
            GEN_AI_USAGE_COST_CURRENCY.to_string(),
            json!(usage.cost_currency()),
        );

        if let Some(request_model) = &usage.request_model {
            self.raw_attributes
                .insert(GEN_AI_REQUEST_MODEL.to_string(), json!(request_model));
        }
        if let Some(response_model) = &usage.response_model {
            self.raw_attributes
                .insert(GEN_AI_RESPONSE_MODEL.to_string(), json!(response_model));
        }
        if let Some(provider_name) = &usage.provider_name {
            self.raw_attributes
                .insert(GEN_AI_SYSTEM.to_string(), json!(provider_name));
        }
    }

    /// Extend the span path.
    ///
    /// This is a hack which helps not to change traceloop auto-instrumentation code. It will
    /// modify autoinstrumented LLM spans to have correct span path.
    ///
    /// NOTE: Nested spans generated by Langchain auto-instrumentation may have the same path
    /// because we don't have a way to set the span name/path in the auto-instrumentation code.
    pub fn extend_span_path(&mut self, span_name: &str) {
        if let Some(serde_json::Value::Array(path)) = self.raw_attributes.get(SPAN_PATH) {
            if path.len() > 0
                && !matches!(path.last().unwrap(), serde_json::Value::String(s) if s == span_name)
            {
                let mut new_path = path.clone();
                new_path.push(serde_json::Value::String(span_name.to_string()));
                self.raw_attributes
                    .insert(SPAN_PATH.to_string(), Value::Array(new_path));
            }
        } else {
            self.raw_attributes.insert(
                SPAN_PATH.to_string(),
                Value::Array(vec![serde_json::Value::String(span_name.to_string())]),
            );
        }
    }

    pub fn update_path(&mut self) {
        self.raw_attributes.insert(
            SPAN_IDS_PATH.to_string(),
            Value::Array(
                self.ids_path()
                    .unwrap_or_default()
                    .into_iter()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
        self.raw_attributes.insert(
            SPAN_PATH.to_string(),
            Value::Array(
                self.path()
                    .unwrap_or_default()
                    .into_iter()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
    }

    pub fn tags(&self) -> Vec<String> {
        let attr_tags = self
            .raw_attributes
            .get(&format!("{ASSOCIATION_PROPERTIES_PREFIX}.tags"));
        let attr_labels = self
            .raw_attributes
            .get(&format!("{ASSOCIATION_PROPERTIES_PREFIX}.labels"));
        let aisdk_tags = self.raw_attributes.get("ai.telemetry.metadata.tags");
        match attr_tags.or(aisdk_tags).or(attr_labels) {
            Some(Value::Array(arr)) => arr
                .iter()
                .map(|v| json_value_to_string(v))
                .collect::<HashSet<String>>()
                .into_iter()
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn metadata(&self) -> Option<HashMap<String, Value>> {
        let mut metadata = self.get_flattened_association_properties("metadata");
        let ai_sdk_metadata = self.get_flattened_properties("ai", "telemetry.metadata");
        metadata.extend(ai_sdk_metadata);
        if metadata.is_empty() {
            None
        } else {
            Some(metadata)
        }
    }

    pub fn has_browser_session(&self) -> Option<bool> {
        if self
            .raw_attributes
            .contains_key(HAS_BROWSER_SESSION_ATTRIBUTE_NAME)
        {
            Some(true)
        } else {
            None
        }
    }

    pub fn is_metadata_only(&self) -> bool {
        self.raw_attributes
            .get(super::span_attributes::SPAN_METADATA_ONLY)
            .is_some_and(|v| *v == Value::Bool(true))
    }

    fn get_flattened_association_properties(&self, entity: &str) -> HashMap<String, Value> {
        self.get_flattened_properties(ASSOCIATION_PROPERTIES_PREFIX, entity)
    }

    fn get_flattened_properties(
        &self,
        attribute_prefix: &str,
        entity: &str,
    ) -> HashMap<String, Value> {
        let mut res = HashMap::new();
        // A single structured (kvlist) attribute; flattened keys below win on conflict.
        if let Some(Value::Object(map)) = self
            .raw_attributes
            .get(&format!("{attribute_prefix}.{entity}"))
        {
            res.extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        let prefix = format!("{attribute_prefix}.{entity}.");
        for (key, value) in self.raw_attributes.iter() {
            if key.starts_with(&prefix) {
                res.insert(
                    key.strip_prefix(&prefix).unwrap().to_string(),
                    value.clone(),
                );
            }
        }
        res
    }

    fn tracing_level(&self) -> Option<TracingLevel> {
        self.raw_attributes
            .get(TRACING_LEVEL_ATTRIBUTE_NAME)
            .and_then(|s| serde_json::from_value(s.clone()).ok())
    }

    fn is_claude_code_span(&self) -> bool {
        self.raw_attributes
            .get("lmnr.internal.claude_code_proxy")
            .is_some_and(|v| *v == Value::Bool(true))
    }

    fn is_skip_cc_span(&self) -> bool {
        self.is_claude_code_span()
            && self
                .raw_attributes
                .get("lmnr.internal.cc_skip_span")
                .is_some_and(|v| *v == Value::Bool(true))
    }
}

impl Span {
    /// An early check to filter out spans. Intended primarily to filter out noise spans from
    /// instrumentations. Assumes the skipped span, may have children, so it's the caller's
    /// responsibility to remove this span from their paths.
    pub fn should_save(&self) -> bool {
        self.attributes.tracing_level() != Some(TracingLevel::Off) && !skip_span_name(&self.name)
    }

    /// Create a span from an OpenTelemetry span.
    ///
    /// This is called on the producer side of the MQ, i.e. at the OTel ingester
    /// side, so it must be lightweight.
    pub fn from_otel_span(otel_span: OtelSpan, project_id: Uuid) -> Self {
        let trace_id = Uuid::from_slice(&otel_span.trace_id).unwrap();

        let span_id = span_id_to_uuid(&otel_span.span_id);

        let parent_span_id = if otel_span.parent_span_id.is_empty() {
            None
        } else {
            Some(span_id_to_uuid(&otel_span.parent_span_id))
        };

        let events = otel_span
            .events
            .into_iter()
            .map(|event| Event::from_otel(event, span_id, project_id, trace_id))
            .collect();

        let attributes = otel_span
            .attributes
            .into_iter()
            .map(|k| (k.key, convert_any_value_to_json_value(k.value)))
            .collect::<HashMap<String, Value>>();

        let override_parent_span = attributes.get(OVERRIDE_PARENT_SPAN_ATTRIBUTE_NAME).cloned();

        let mut span = Span {
            span_id,
            project_id,
            trace_id,
            parent_span_id,
            name: otel_span.name,
            attributes: SpanAttributes::new(attributes),
            start_time: Utc.timestamp_nanos(otel_span.start_time_unix_nano as i64),
            end_time: Utc.timestamp_nanos(otel_span.end_time_unix_nano as i64),
            events,
            ..Default::default()
        };

        // Only set span type and handle basic attribute overrides - keep this lightweight
        span.span_type = span.attributes.span_type();

        // Spans with this attribute are wrapped in a NonRecordingSpan that, and we only
        // do that when we add a new span to a trace as a root span.
        if let Some(Value::Bool(true)) = override_parent_span {
            span.parent_span_id = None;
        }

        span
    }

    /// Parse and enrich span attributes for input/output extraction.
    /// This is called on the consumer side where we can afford heavier processing.
    pub fn parse_and_enrich_attributes(&mut self) {
        // Get the raw attributes map for parsing
        if self.attributes.raw_attributes.is_empty() {
            return;
        }

        self.attributes.normalize_aisdk_attributes();
        // Before the GenAI block below consumes `gen_ai.*.messages`.
        self.drop_openinference_message_duplicates();

        if self.is_llm_span() {
            if self
                .attributes
                .raw_attributes
                .get("gen_ai.prompt.0.role")
                .is_some()
                || self
                    .attributes
                    .raw_attributes
                    .get("gen_ai.prompt.0.content")
                    .is_some()
            {
                let input_messages = input_chat_messages_from_genai_attributes(
                    &mut self.attributes.raw_attributes,
                    "gen_ai.prompt",
                );

                self.input = Some(json!(input_messages));
                self.output = output_from_genai_attributes(&mut self.attributes.raw_attributes);
            } else if let Some(stringified_value) = self
                .attributes
                .raw_attributes
                .get("ai.prompt.messages")
                .and_then(|v| v.as_str())
            {
                if let Ok(prompt_messages_val) = serde_json::from_str::<Value>(stringified_value) {
                    if let Ok(input_messages) = input_chat_messages_from_json(&prompt_messages_val)
                    {
                        self.input = Some(json!(input_messages));
                    }
                }

                if let Some(output) = try_parse_ai_sdk_output(&mut self.attributes.raw_attributes) {
                    self.output = Some(output);
                }
                convert_ai_sdk_tool_calls(&mut self.attributes.raw_attributes);
            }

            // Gated on the emitter marker: to other instrumentations the same bare
            // `gen_ai.prompt` / `gen_ai.completion` keys mean a plain string.
            if openrouter::is_openrouter_span(&self.attributes) {
                if let Some(input) = openrouter::take_input(&mut self.attributes.raw_attributes) {
                    self.input = Some(input);
                }
                if let Some(output) = openrouter::take_output(&mut self.attributes.raw_attributes) {
                    self.output = Some(output);
                }
            }

            // OTel GenAI semantic conventions — `gen_ai.input.messages` /
            // `gen_ai.output.messages` carry a JSON array of `{role, parts: [...]}`
            // objects. Preserve the native format end-to-end (the frontend parses it);
            // we only (a) parse the attribute if it's still a serialised string and
            // (b) prepend `gen_ai.system_instructions` as a synthetic `role: "system"`
            // message so the system prompt threads into the same message array.
            let system_instructions = self
                .attributes
                .raw_attributes
                .remove(GEN_AI_SYSTEM_INSTRUCTIONS)
                .map(|v| parse_genai_messages_attribute(&v));
            if let Some(input) = self.attributes.raw_attributes.remove(GEN_AI_INPUT_MESSAGES) {
                let mut parsed = parse_genai_messages_attribute(&input);
                if let Some(sys) = system_instructions {
                    parsed = prepend_system_instructions(parsed, sys);
                }
                self.input = Some(parsed);
            } else if let Some(sys) = system_instructions {
                // `system_instructions` present but no `gen_ai.input.messages`. Only
                // surface it as a standalone system message when `self.input` is still
                // empty — otherwise we'd clobber whatever the old-format handlers
                // (`gen_ai.prompt.0.*` / `ai.prompt.messages`) already extracted.
                if self.input.is_none() {
                    self.input = Some(prepend_system_instructions(Value::Array(vec![]), sys));
                }
            }
            if let Some(output) = self
                .attributes
                .raw_attributes
                .remove(GEN_AI_OUTPUT_MESSAGES)
            {
                self.output = Some(parse_genai_messages_attribute(&output));
            }
        }

        // OTel GenAI tool spans (pydantic_ai's `execute_tool {name}`). These aren't LLM spans,
        // so they don't go through the LLM path — handle them separately. Gate on
        // `span_type == Tool` (which `span_type()` already infers from `gen_ai.operation.name`
        // or the `gen_ai.tool.call.*` fallback) so we don't clobber LLM-span input/output if a
        // spec-violating emitter mixes LLM message attrs with tool-call attrs on the same span.
        if self.span_type == SpanType::Tool {
            if let Some(args) = self
                .attributes
                .raw_attributes
                .remove(GEN_AI_TOOL_CALL_ARGUMENTS)
            {
                self.input = Some(parse_genai_messages_attribute(&args));
            }
            if let Some(result) = self
                .attributes
                .raw_attributes
                .remove(GEN_AI_TOOL_CALL_RESULT)
            {
                self.output = Some(parse_genai_messages_attribute(&result));
            }
        }

        // OTel GenAI: rename spans to the user-supplied tool/agent name when present.
        // pydantic_ai (and other spec-compliant emitters) use names like
        // "execute_tool get_weather" / "invoke_agent my_agent", which duplicate the
        // operation prefix already exposed via `gen_ai.operation.name`. Strip it so the
        // transcript shows the bare tool/agent name. Path's last segment is updated in
        // lockstep so `lmnr.span.path` stays consistent.
        let op = self
            .attributes
            .raw_attributes
            .get(GEN_AI_OPERATION_NAME)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let Some(op) = op.as_deref() {
            let new_name = match op {
                "execute_tool" => self.attributes.raw_attributes.get(GEN_AI_TOOL_NAME),
                "invoke_agent" => self.attributes.raw_attributes.get(GEN_AI_AGENT_NAME),
                _ => None,
            }
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

            if let Some(new_name) = new_name {
                if new_name != self.name {
                    rename_last_span_in_path(
                        &mut self.attributes.raw_attributes,
                        &self.name,
                        &new_name,
                    );
                    self.name = new_name;
                }
            }
        }

        // OTel GenAI retrieval / memory spans keep their Default type; only their content is
        // lifted into input/output. Query texts are plain strings, so they are not JSON-parsed.
        let raw_attributes = &mut self.attributes.raw_attributes;
        let search_keys = match op.as_deref() {
            Some("retrieval") => Some((GEN_AI_RETRIEVAL_QUERY_TEXT, GEN_AI_RETRIEVAL_DOCUMENTS)),
            Some("search_memory") => Some((GEN_AI_MEMORY_QUERY_TEXT, GEN_AI_MEMORY_RECORDS)),
            _ => None,
        };
        if let Some((query_key, results_key)) = search_keys {
            if let Some(query) = raw_attributes.remove(query_key) {
                self.input = Some(query);
            }
            if let Some(results) = raw_attributes.remove(results_key) {
                self.output = Some(parse_genai_messages_attribute(&results));
            }
        }
        // On writes, `gen_ai.memory.records` holds what the caller asked to store.
        if matches!(
            op.as_deref(),
            Some("create_memory" | "update_memory" | "upsert_memory")
        ) {
            if let Some(records) = raw_attributes.remove(GEN_AI_MEMORY_RECORDS) {
                self.input = Some(parse_genai_messages_attribute(&records));
            }
        }

        // try parsing LiteLLM inner span for well-known providers
        if self.name == "raw_gen_ai_request" {
            self.input = self
                .input
                .take()
                .or(self
                    .attributes
                    .raw_attributes
                    .get("llm.openai.messages")
                    .cloned())
                .or(self
                    .attributes
                    .raw_attributes
                    .get("llm.anthropic.messages")
                    .cloned());

            self.output = self
                .output
                .take()
                .or(self
                    .attributes
                    .raw_attributes
                    .get("llm.openai.choices")
                    .cloned())
                .or(self
                    .attributes
                    .raw_attributes
                    .get("llm.anthropic.content")
                    .cloned());
        }

        // Vercel AI SDK (< v7) wraps every "raw" LLM span (`.doGenerate` / `.doStream`) in an
        // additional `ai.generateText` / `ai.streamText` / ... span, which repeats the child's
        // prompt and response. Drop that copy rather than storing the conversation twice.
        if self.is_ai_sdk_wrapper_span() {
            if !self.is_llm_span() {
                for key in AISDK_WRAPPER_CONTENT_ATTRIBUTES {
                    self.attributes.raw_attributes.remove(*key);
                }
            } else if let Some(Value::String(s)) = self.attributes.raw_attributes.get("ai.prompt") {
                let ai_prompt = serde_json::from_str::<Value>(s)
                    .unwrap_or(serde_json::Value::String(s.clone()));
                if let Some(messages_value) = ai_prompt.get("messages") {
                    let mut messages =
                        input_chat_messages_from_json(&messages_value).unwrap_or_default();
                    let system = ai_prompt
                        .get("system")
                        .and_then(|v| v.as_str())
                        .map(|v| v.to_string());
                    if let Some(system) = system {
                        messages.insert(
                            0,
                            ChatMessage {
                                role: "system".to_string(),
                                content: ChatMessageContent::Text(system),
                                tool_call_id: None,
                            },
                        );
                    }
                    self.input = Some(serde_json::to_value(messages).unwrap());
                }
                self.output = self
                    .output
                    .take()
                    .or(try_parse_ai_sdk_output(&mut self.attributes.raw_attributes));
            }
            // Rename AI SDK spans to what's set by telemetry.functionId
            if let Some(Value::String(s)) = self.attributes.raw_attributes.get("operation.name") {
                if s.starts_with(&format!("{} ", self.name)) {
                    let new_name = s
                        .strip_prefix(&format!("{} ", self.name))
                        .unwrap_or(&self.name)
                        .to_string();
                    rename_last_span_in_path(
                        &mut self.attributes.raw_attributes,
                        &self.name,
                        &new_name,
                    );
                    self.name = new_name;
                }
            }
            convert_ai_sdk_tool_calls(&mut self.attributes.raw_attributes);
        }

        if self.is_ai_sdk_tool_call_span() {
            self.span_type = SpanType::Tool;
            if let Some(Value::String(name)) =
                self.attributes.raw_attributes.remove("ai.toolCall.name")
            {
                self.name = name;
            }
            if let Some(args_value) = self.attributes.raw_attributes.remove("ai.toolCall.args") {
                if let Value::String(s) = &args_value {
                    if let Ok(args) = serde_json::from_str::<Value>(s) {
                        self.input = Some(args);
                    } else {
                        self.input = Some(args_value);
                    }
                } else {
                    self.input = Some(args_value);
                }
            }
            if let Some(result_value) = self.attributes.raw_attributes.remove("ai.toolCall.result")
            {
                if let Value::String(s) = &result_value {
                    if let Ok(result) = serde_json::from_str::<Value>(s) {
                        self.output = Some(result);
                    } else {
                        self.output = Some(result_value);
                    }
                } else {
                    self.output = Some(result_value);
                }
            }
        }

        // Traceloop hard-codes these attributes to LangChain auto-instrumented spans.
        // Take their values if input/output are not already set.
        self.input = self.input.take().or(self
            .attributes
            .raw_attributes
            .get("traceloop.entity.input")
            .cloned());
        self.output = self.output.take().or(self
            .attributes
            .raw_attributes
            .get("traceloop.entity.output")
            .cloned());

        // Ignore inputs for Traceloop Langchain RunnableSequence spans
        if self.name.starts_with("RunnableSequence")
            && self
                .attributes
                .raw_attributes
                .get("traceloop.entity.name")
                .map(|s| json_value_to_string(s) == "RunnableSequence")
                .unwrap_or(false)
        {
            self.input = None;
        }

        // If an LLM span is sent manually, we prefer `lmnr.span.input` and `lmnr.span.output`
        // attributes over gen_ai/vercel/LiteLLM attributes.
        // Therefore this block is outside and after the LLM span type check.
        //
        // Both keys are `remove`d, not read: the value is copied into
        // `span.input` / `span.output`, and `should_keep_attribute` drops them
        // before they reach ClickHouse anyway — so keeping them would only
        // duplicate the payload over the queue. Strings are JSON-parsed; structured
        // (AnyValue kvlist/array) values are taken verbatim.
        if let Some(input) = self
            .attributes
            .raw_attributes
            .remove(INPUT_ATTRIBUTE_NAME)
            .and_then(parse_lmnr_payload_attribute)
        {
            if self.is_llm_span() {
                let input_messages = input_chat_messages_from_json(&input);
                if let Ok(input_messages) = input_messages {
                    self.input = Some(json!(input_messages));
                } else {
                    self.input = Some(input);
                }
            } else {
                self.input = Some(input);
            }
        }
        if let Some(output) = self
            .attributes
            .raw_attributes
            .remove(OUTPUT_ATTRIBUTE_NAME)
            .and_then(parse_lmnr_payload_attribute)
        {
            // TODO: try parse output as ChatMessage with tool calls
            self.output = Some(output);
        }

        if let Some(TracingLevel::MetaOnly) = self.attributes.tracing_level() {
            self.input = None;
            self.output = None;
        }
    }

    /// Must run after `parse_and_enrich_attributes` + `convert_span_to_provider_format`.
    /// Input and output are charged separately via `increment_size_bytes` (dedup'd LLM
    /// spans pay for the hash array + newly-inserted content; everyone else pays for the
    /// raw JSON), so both are excluded here — the post-dedup loop in `processor.rs` owns
    /// their accounting symmetrically.
    /// `raw_attributes` is filtered via `should_keep_attribute` to match what CH stores
    /// in the `attributes` column — attributes like `ai.prompt.messages` are copied into
    /// `span.input` during parsing but dropped from the CH attributes blob, so counting
    /// them here would double-bill against the input charge. (`lmnr.span.input` /
    /// `lmnr.span.output` are already gone by this point — `parse_and_enrich_attributes`
    /// removes them — but `should_keep_attribute` still covers legacy spans that reach
    /// the consumer unparsed.)
    pub fn estimate_size_bytes_no_payload(&mut self) {
        let size_bytes = 16 // span_id
            + 16 // trace_id
            + 16 // parent_span_id
            + 8  // start_time
            + 8  // end_time
            + self.name.len()
            + self
                .attributes
                .raw_attributes
                .iter()
                .filter(|(k, _)| should_keep_attribute(k))
                .map(|(k, v)| k.len() + estimate_json_size(v))
                .sum::<usize>()
            + self
                .events
                .iter()
                .map(|event| event.estimate_size_bytes())
                .sum::<usize>();
        self.size_bytes = size_bytes;
    }

    pub fn increment_size_bytes(&mut self, added: usize) {
        self.size_bytes = self.size_bytes.saturating_add(added);
    }

    /// Check if the span is the wrapper of a tool call made by AI SDK on behalf
    /// of the user, when `execute` was register in tool definitions when calling
    /// `generateText`
    fn is_ai_sdk_tool_call_span(&self) -> bool {
        // "or" here so this doesn't break if AI SDK renames the span
        self.name == "ai.toolCall"
            || (self
                .attributes
                .raw_attributes
                .contains_key("ai.toolCall.name")
                || self
                    .attributes
                    .raw_attributes
                    .contains_key("ai.toolCall.id"))
    }

    /// AI SDK operation span above the LLM call. `ai.prompt` is only ever set on these;
    /// the Laminar SDK replaces it with a `"_"` placeholder (AI SDK v7 integration, and
    /// v5/v6 wrappers once their content is stripped) so older app-servers still rename.
    /// openinference with `OPENINFERENCE_ENABLE_GENAI_SEMCONV` writes each conversation twice:
    /// the flattened `llm.*_messages.N.*` keys and their `gen_ai.*.messages` copy. Keep the
    /// GenAI copy only, per direction, so a span without it keeps its openinference messages.
    fn drop_openinference_message_duplicates(&mut self) {
        let raw_attributes = &mut self.attributes.raw_attributes;
        if !raw_attributes.contains_key(OPENINFERENCE_SPAN_KIND) {
            return;
        }
        for (genai_key, prefix) in OPENINFERENCE_MESSAGE_ATTRIBUTE_PREFIXES {
            if raw_attributes.contains_key(*genai_key) {
                raw_attributes.retain(|key, _| !key.starts_with(prefix));
            }
        }
    }

    fn is_ai_sdk_wrapper_span(&self) -> bool {
        self.attributes.raw_attributes.contains_key("ai.prompt")
            || self
                .attributes
                .raw_attributes
                .get("ai.operationId")
                .and_then(|v| v.as_str())
                .is_some_and(|id| AISDK_WRAPPER_OPERATION_IDS.contains(&id))
    }

    pub fn is_llm_span(&self) -> bool {
        let is_cached_llm_span = self.attributes.span_type() == SpanType::Cached
            && self
                .attributes
                .raw_attributes
                .get("lmnr.span.original_type")
                == Some(&Value::String("LLM".to_string()));
        !self.is_ai_sdk_tool_call_span()
            && (self.attributes.span_type() == SpanType::LLM
                || is_cached_llm_span
                || self.span_type == SpanType::LLM)
    }

    pub fn should_record_to_clickhouse(&self) -> bool {
        // This function is intended to filter out "signal" spans from record to clickhouse.
        // Signal spans are assumed to be leaf spans, so they are not removed from path.
        // They could be LLM spans though, so this check can/should be performed after
        // aggregating trace token/cost stats.

        // Metadata-only virtual spans (POST /v1/traces/metadata) carry only a metadata
        // patch — they must never be recorded as real spans.
        if self.attributes.is_metadata_only() {
            return false;
        }

        // One of the signal spans is the span that carries the attribute to indicate whether
        // the trace has a browser session or not and is named "cdp_use.session".
        if self.attributes.has_browser_session().unwrap_or(false) && self.name == "cdp_use.session"
        {
            return false;
        }
        // Older Claude Code made LLM calls inside Bash tool calls, and we don't need these
        // spans.
        if self.name == "anthropic.messages" {
            // New versions of our proxy annotate this via attributes
            if self.attributes.is_skip_cc_span() {
                return false;
            }
            // For older versions of our proxy, apply similar heuristics here directly
            if self.attributes.is_claude_code_span()
                && (self
                    .attributes
                    .request_model()
                    .is_some_and(|m| m.to_lowercase().contains("haiku"))
                || self
                    .attributes
                    .response_model()
                    .is_some_and(|m| m.to_lowercase().contains("haiku"))
                )
                // input check is relatively heavy, so perform it after simpler checks
                && self.is_input_cc_bash_check()
            {
                return false;
            }
        }
        true
    }

    fn is_input_cc_bash_check(&self) -> bool {
        // We stringify the input for this check, which causes newline chars to be escaped.
        static IS_DISPLAYING_CONTENT_REGEX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            "Format your response as:(?:\\\\n)*<is_displaying_contents>(?:\\\\n)*(?:true|false)(?:\\\\n)*</is_displaying_contents>(?:\\\\n)*<filepaths>(?:\\\\n)*path/to/file1(?:\\\\n)*path/to/file2(?:\\\\n)*</filepaths>"
        ).unwrap()
        });
        static PREFIX_DETECTION_REGEX: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                "<policy_spec>(?:\\\\n)*# Claude (?:Code ){1,2}Bash command prefix detection",
            )
            .unwrap()
        });
        static COMMAND_REGEX: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("(?:\\\\n)*[Cc]ommand: ").unwrap());

        let maybe_input_str = self.input.as_ref().map(|i| json_value_to_string(i));
        let is_displaying_content = maybe_input_str
            .as_ref()
            .is_some_and(|s| IS_DISPLAYING_CONTENT_REGEX.is_match(s));

        if is_displaying_content {
            return true;
        }

        let prefix_detection = maybe_input_str
            .as_ref()
            .is_some_and(|s| PREFIX_DETECTION_REGEX.is_match(s) && COMMAND_REGEX.is_match(s));
        if prefix_detection {
            return true;
        }
        false
    }
}

/// Maps the OTel well-known `gen_ai.provider.name` values that differ from the provider
/// prefixes in `model_costs` (e.g. `aws.bedrock` -> `bedrock`). Other values pass through.
fn semconv_provider_to_cost_provider(provider: &str) -> &str {
    match provider.to_lowercase().trim() {
        "aws.bedrock" => "bedrock",
        "gcp.vertex_ai" => "vertex_ai",
        "gcp.gemini" => "gemini",
        "azure.ai.openai" => "azure",
        "azure.ai.inference" => "azure_ai",
        "mistral_ai" => "mistral",
        "x_ai" => "xai",
        "ibm.watsonx.ai" => "watsonx",
        _ => provider,
    }
}

pub fn should_keep_attribute(attribute: &str) -> bool {
    // do not duplicate function input/output as they are stored in DEFAULT span's input/output
    if attribute == INPUT_ATTRIBUTE_NAME || attribute == OUTPUT_ATTRIBUTE_NAME {
        return false;
    }
    // remove traceloop.entity.input/output as we parse them to span's input/output
    // These are hard-coded by opentelemetry-instrumentation-langchain for some of
    // the deeply nested spans
    if attribute == "traceloop.entity.input" || attribute == "traceloop.entity.output" {
        return false;
    }

    if attribute == "traceloop.entity.path" {
        return false;
    }

    if attribute == OVERRIDE_PARENT_SPAN_ATTRIBUTE_NAME {
        return false;
    }

    // OpenLLMetry
    // remove gen_ai.prompt/completion attributes as they are stored in LLM span's input/output
    if GEN_AI_CONTENT_OR_ROLE_ATTRIBUTE_REGEX.is_match(attribute) {
        return false;
    }

    // older LiteLLM
    // remove SpanAttributes.LLM_PROMPTS/COMPLETIONS attributes as they are stored in LLM span's input/output;
    if LEGACY_LITELLM_CONTENT_OR_ROLE_ATTRIBUTE_REGEX.is_match(attribute) {
        return false;
    }

    // AI SDK
    // remove ai.prompt.messages as it is stored in AI SDK span inputs
    if attribute == "ai.prompt.messages" || attribute == "ai.prompt" {
        return false;
    }

    // Newer AI SDK operation-prefixed attributes that have been normalized to
    // standard `ai.*` / `gen_ai.*` keys. Remove the originals to save storage.
    const AISDK_NORMALIZED_SUFFIXES: &[&str] = &[
        ".prompt.messages",
        ".response.text",
        ".response.object",
        ".usage.inputTokens",
        ".usage.outputTokens",
        ".usage.cachedInputTokens",
    ];
    if AISDK_OPERATION_PREFIXES
        .iter()
        .any(|p| attribute.starts_with(&format!("{p}.")))
        && AISDK_NORMALIZED_SUFFIXES
            .iter()
            .any(|s| attribute.ends_with(s))
    {
        return false;
    }

    true
}

/// Currency of Laminar's model price tables, so of every cost Laminar calculates itself.
pub const DEFAULT_COST_CURRENCY: &str = "USD";

#[derive(Default)]
pub struct SpanUsage {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub reasoning_tokens: i64,
    pub input_cost: f64,
    pub output_cost: f64,
    pub total_cost: f64,
    pub request_model: Option<String>,
    pub response_model: Option<String>,
    pub provider_name: Option<String>,
    /// Currency the emitter reported along with its own costs. `None` when Laminar
    /// calculated the costs from its price tables, which are in `DEFAULT_COST_CURRENCY`.
    pub cost_currency: Option<String>,
}

impl SpanUsage {
    /// ISO 4217 code of `input_cost`, `output_cost` and `total_cost`.
    pub fn cost_currency(&self) -> &str {
        self.cost_currency
            .as_deref()
            .unwrap_or(DEFAULT_COST_CURRENCY)
    }
}

fn input_chat_messages_from_genai_attributes(
    attributes: &mut HashMap<String, Value>,
    prefix: &str,
) -> Vec<ChatMessage> {
    let mut input_messages: Vec<ChatMessage> = vec![];

    let prompt_message_count = attributes
        .keys()
        .filter_map(|k| {
            GEN_AI_PROMPT_ATTRIBUTE_REGEX
                .captures(k)
                .and_then(|m| m.get(1).and_then(|s| s.as_str().parse::<usize>().ok()))
        })
        .max()
        .unwrap_or(0);

    for i in 0..=prompt_message_count {
        let tool_calls = parse_tool_calls(attributes, &format!("{prefix}.{i}"));
        let content = if let Some(serde_json::Value::String(s)) =
            attributes.remove(&format!("{prefix}.{i}.content"))
        {
            s
            // Some instrumentations send reasoning as a separate field
            // While others like Anthropic send it as a separate message with role "reasoning"
        } else if let Some(serde_json::Value::String(s)) =
            attributes.remove(&format!("{prefix}.{i}.reasoning"))
        {
            s
        } else {
            "".to_string()
        };

        let role = if let Some(serde_json::Value::String(s)) =
            attributes.remove(&format!("{prefix}.{i}.role"))
        {
            s
        } else if tool_calls.is_empty() {
            "user".to_string()
        } else {
            "assistant".to_string()
        };
        let tool_call_id = attributes
            .get(&format!("{prefix}.{i}.tool_call_id"))
            .and_then(|v| v.as_str())
            .map(String::from);

        input_messages.push(ChatMessage {
            tool_call_id,
            role,
            content: match parts_from_json_string(&content) {
                Some(mut parts) => {
                    for tool_call in tool_calls {
                        parts.push(ChatMessageContentPart::ToolCall(tool_call));
                    }

                    ChatMessageContent::ContentPartList(parts)
                }
                None => {
                    if !tool_calls.is_empty() {
                        let mut parts = Vec::new();
                        if !content.is_empty() {
                            parts.push(ChatMessageContentPart::Text(ChatMessageText {
                                text: content,
                            }));
                        }
                        for tool_call in tool_calls {
                            parts.push(ChatMessageContentPart::ToolCall(tool_call));
                        }
                        ChatMessageContent::ContentPartList(parts)
                    } else {
                        ChatMessageContent::Text(content)
                    }
                }
            },
        });
    }

    input_messages
}

fn input_chat_messages_from_json(input: &serde_json::Value) -> Result<Vec<ChatMessage>> {
    if let Some(messages) = input.as_array() {
        messages
            .iter()
            .map(|message| {
                let Some(role) = message.get("role").and_then(|v| v.as_str()) else {
                    return Err(anyhow::anyhow!("Can't find role in message"));
                };
                let Some(otel_content) = message.get("content") else {
                    return Err(anyhow::anyhow!("Can't find content in message"));
                };
                let tool_call_id = message
                    .get("tool_call_id")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let content = match otel_content
                    .as_array()
                    .and_then(|parts| content_parts_from_instrumentation(parts))
                {
                    Some(parts) => ChatMessageContent::ContentPartList(parts),
                    None => ChatMessageContent::Text(json_value_to_string(&otel_content)),
                };
                Ok(ChatMessage {
                    role: role.to_string(),
                    content,
                    tool_call_id,
                })
            })
            .collect()
    } else {
        Err(anyhow::anyhow!("Input is not a list"))
    }
}

/// Content parts from a content attribute holding a JSON array of parts.
fn parts_from_json_string(content: &str) -> Option<Vec<ChatMessageContentPart>> {
    serde_json::from_str::<Vec<Value>>(content)
        .ok()
        .and_then(|parts| content_parts_from_instrumentation(&parts))
}

/// Parse a `gen_ai.*` attribute that is either a JSON string (the common case
/// when the SDK serialises a message array) or an already-structured Value.
pub(super) fn parse_genai_messages_attribute(value: &Value) -> Value {
    match value {
        Value::String(s) => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| Value::String(s.clone()))
        }
        other => other.clone(),
    }
}

/// `lmnr.span.input` / `lmnr.span.output`: a JSON string from our SDKs, or a structured
/// AnyValue from other emitters. An empty AnyValue (`null`) means no payload.
fn parse_lmnr_payload_attribute(value: Value) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::String(s) => Some(serde_json::from_str::<Value>(&s).unwrap_or(Value::String(s))),
        other => Some(other),
    }
}

/// Prepend `gen_ai.system_instructions` to an already-parsed
/// `gen_ai.input.messages` value as a synthetic `{role: "system", parts: [...]}`
/// entry. The native GenAI shape is preserved end-to-end; the frontend handles
/// rendering of the message array. `system_instructions` may itself be an array
/// of parts (the common case) or a bare string, which we wrap in a text part.
fn prepend_system_instructions(messages: Value, system: Value) -> Value {
    let parts = match system {
        Value::Array(parts) => parts,
        Value::String(s) if !s.is_empty() => vec![json!({"type": "text", "content": s})],
        other => vec![other],
    };
    let system_msg = json!({ "role": "system", "parts": parts });
    match messages {
        Value::Array(mut arr) => {
            arr.insert(0, system_msg);
            Value::Array(arr)
        }
        // `input.messages` wasn't an array (malformed payload). Wrap both in an
        // array so the system prompt is still visible alongside the raw value.
        other => Value::Array(vec![system_msg, other]),
    }
}

fn convert_ai_sdk_tool_calls(attributes: &mut HashMap<String, Value>) {
    if let Some(aisdk_tools) = attributes.remove("ai.prompt.tools") {
        if let Value::Array(tools) = aisdk_tools {
            attributes.insert(
                "ai.prompt.tools".to_string(),
                serde_json::Value::Array(
                    tools
                        .into_iter()
                        .map(|tool| match &tool {
                            serde_json::Value::String(s) => {
                                serde_json::from_str::<HashMap<String, serde_json::Value>>(s)
                                    .map(|m| serde_json::to_value(m).unwrap())
                                    .unwrap_or(tool)
                            }
                            _ => tool,
                        })
                        .collect(),
                ),
            );
        }
    }
}

fn output_from_genai_attributes(
    attributes: &mut HashMap<String, Value>,
) -> Option<serde_json::Value> {
    let mut out_vec = Vec::new();
    let completion_message_count = attributes
        .keys()
        .filter_map(|k| {
            GEN_AI_COMPLETION_ATTRIBUTE_REGEX
                .captures(k)
                .and_then(|m| m.get(1).and_then(|s| s.as_str().parse::<usize>().ok()))
        })
        .max()
        .unwrap_or(0);

    for i in 0..=completion_message_count {
        if let Some(message_output) =
            output_message_from_genai_attributes(attributes, &format!("gen_ai.completion.{i}"))
        {
            out_vec.push(serde_json::to_value(message_output).unwrap());
        }
    }
    if out_vec.is_empty() {
        None
    } else {
        Some(serde_json::Value::Array(out_vec))
    }
}

fn output_message_from_genai_attributes(
    attributes: &mut HashMap<String, Value>,
    prefix: &str,
) -> Option<ChatMessage> {
    let msg_content = attributes
        .remove(&format!("{prefix}.content"))
        // Some instrumentations send reasoning as a separate field
        .or(attributes.remove(&format!("{prefix}.reasoning")));
    let msg_role = attributes
        .remove(&format!("{prefix}.role"))
        .map(|v| match v {
            Value::String(s) => s,
            _ => v.to_string(),
        })
        .unwrap_or("assistant".to_string());

    let tool_calls = parse_tool_calls(attributes, prefix);

    let content_parts = if let Some(Value::String(s)) = msg_content {
        if let Some(parts) = parts_from_json_string(&s) {
            parts
        } else {
            if s.is_empty() || s == "\"\"" {
                vec![]
            } else {
                vec![ChatMessageContentPart::Text(ChatMessageText { text: s })]
            }
        }
    } else {
        vec![]
    };
    let tool_call_parts = tool_calls
        .into_iter()
        .map(|tool_call| ChatMessageContentPart::ToolCall(tool_call))
        .collect::<Vec<_>>();

    if content_parts.is_empty() && tool_call_parts.is_empty() {
        None
    } else {
        Some(ChatMessage {
            role: msg_role,
            content: ChatMessageContent::ContentPartList(
                content_parts.into_iter().chain(tool_call_parts).collect(),
            ),
            tool_call_id: None,
        })
    }
}

fn parse_tool_calls(attributes: &HashMap<String, Value>, prefix: &str) -> Vec<ChatMessageToolCall> {
    let mut tool_calls = Vec::new();
    let mut i = 0;

    while let Some(serde_json::Value::String(tool_call_name)) = attributes
        .get(&format!("{prefix}.tool_calls.{i}.name"))
        .or(attributes.get(&format!("{prefix}.function_call.name")))
    {
        let is_litellm_tool_call = attributes
            .get(&format!("{prefix}.function_call.name"))
            .is_some()
            && attributes
                .get(&format!("{prefix}.tool_calls.{i}.name"))
                .is_none();
        let tool_call_id = attributes
            .get(&format!("{prefix}.tool_calls.{i}.id"))
            .or(attributes.get(&format!("{prefix}.function_call.id")))
            .and_then(|id| id.as_str())
            .map(String::from);
        let tool_call_arguments_raw = attributes
            .get(&format!("{prefix}.tool_calls.{i}.arguments"))
            .or(attributes.get(&format!("{prefix}.function_call.arguments")));
        let tool_call_arguments: Option<Value> = match tool_call_arguments_raw {
            Some(serde_json::Value::String(s)) => {
                let parsed = serde_json::from_str::<IndexMap<String, Value>>(s);
                if let Ok(parsed) = parsed {
                    serialize_indexmap(parsed)
                } else {
                    Some(serde_json::Value::String(s.clone()))
                }
            }
            _ => tool_call_arguments_raw.cloned(),
        };
        let tool_call = ChatMessageToolCall {
            name: tool_call_name.clone(),
            id: tool_call_id,
            arguments: tool_call_arguments,
        };
        tool_calls.push(tool_call);
        i += 1;
        if is_litellm_tool_call {
            // LiteLLM indexes tool calls by gen_ai.completion.N, i.e. parallel
            // tool calls are like two completion messages. We break to avoid
            // infinite loop.
            break;
        }
    }
    tool_calls
}

fn try_parse_ai_sdk_output(attributes: &mut HashMap<String, Value>) -> Option<serde_json::Value> {
    let mut content_parts = Vec::new();

    if let Some(serde_json::Value::String(s)) = attributes.remove("ai.response.text") {
        if !s.is_empty() {
            content_parts.push(ChatMessageContentPart::Text(ChatMessageText { text: s }));
        }
    }
    if let Some(serde_json::Value::String(s)) = attributes.remove("ai.response.object") {
        let content = serde_json::from_str::<serde_json::Value>(&s)
            .unwrap_or(serde_json::Value::String(s.clone()));
        content_parts.push(ChatMessageContentPart::Text(ChatMessageText {
            text: json_value_to_string(&content),
        }));
    }
    if let Some(serde_json::Value::String(s)) = attributes.remove("ai.response.toolCalls") {
        if let Ok(tool_call_values) =
            serde_json::from_str::<Vec<HashMap<String, serde_json::Value>>>(&s)
        {
            let tool_calls = parse_ai_sdk_tool_calls(tool_call_values)
                .iter()
                .map(|tool_call| ChatMessageContentPart::ToolCall(tool_call.clone()))
                .collect::<Vec<_>>();
            content_parts.extend(tool_calls);
        }
    }

    if content_parts.is_empty() {
        None
    } else {
        // form as a message array
        Some(serde_json::Value::Array(vec![
            serde_json::to_value(ChatMessage {
                role: "assistant".to_string(),
                content: ChatMessageContent::ContentPartList(content_parts),
                tool_call_id: None,
            })
            .unwrap(),
        ]))
    }
}

fn parse_ai_sdk_tool_calls(
    tool_calls: Vec<HashMap<String, serde_json::Value>>,
) -> Vec<ChatMessageToolCall> {
    tool_calls
        .iter()
        .filter_map(|tool_call| {
            tool_call.get("toolName").map(|tool_name| {
                let args_value = tool_call
                    .get("args")
                    .or(tool_call.get("input"))
                    .cloned()
                    .unwrap_or_default();
                let args = if let serde_json::Value::String(s) = &args_value {
                    serde_json::from_str::<IndexMap<String, serde_json::Value>>(s).ok()
                } else {
                    serde_json::from_value::<IndexMap<String, serde_json::Value>>(args_value).ok()
                };
                ChatMessageToolCall {
                    name: json_value_to_string(tool_name),
                    id: tool_call.get("toolCallId").map(json_value_to_string),
                    arguments: args.and_then(serialize_indexmap),
                }
            })
        })
        .collect::<Vec<_>>()
}

fn rename_last_span_in_path(attributes: &mut HashMap<String, Value>, from: &str, to: &str) {
    if let Some(path_value) = attributes.get_mut(SPAN_PATH) {
        if let Some(path_array) = path_value.as_array_mut() {
            if let Some(last) = path_array.last_mut() {
                if last.as_str() == Some(from) {
                    *last = serde_json::Value::String(to.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        opentelemetry_proto::opentelemetry_proto_common_v1::{
            AnyValue, ArrayValue, KeyValue, KeyValueList, any_value,
        },
        traces::span_attributes::{
            GEN_AI_COMPLETION, GEN_AI_PROMPT, OPENROUTER_SPAN_INPUT, OPENROUTER_SPAN_OUTPUT,
            OPENROUTER_SPAN_TYPE,
        },
    };
    use serde_json::json;

    fn release_of(value: Value) -> Option<String> {
        SpanAttributes::new(HashMap::from([(SPAN_RELEASE.to_string(), value)])).release()
    }

    #[test]
    fn release_cuts_full_sha_to_short_lowercase() {
        assert_eq!(
            release_of(json!("0123456789ABCDEF0123456789abcdef01234567")),
            Some("0123456".to_string())
        );
        assert_eq!(
            release_of(json!("  0123456789abcdef0123456789abcdef01234567\n")),
            Some("0123456".to_string())
        );
    }

    #[test]
    fn release_keeps_other_values_verbatim() {
        assert_eq!(release_of(json!("abc1234")), Some("abc1234".to_string()));
        assert_eq!(release_of(json!("ABC1234")), Some("ABC1234".to_string()));
        assert_eq!(release_of(json!("agent:42")), Some("agent:42".to_string()));
        // 41 hex chars is not a SHA-1.
        let not_sha = "0".repeat(41);
        assert_eq!(release_of(json!(not_sha)), Some(not_sha));
    }

    #[test]
    fn release_drops_empty_and_non_string_values() {
        assert_eq!(release_of(json!("")), None);
        assert_eq!(release_of(json!("   ")), None);
        assert_eq!(release_of(json!(42)), None);
        assert_eq!(SpanAttributes::default().release(), None);
    }

    #[test]
    fn release_is_capped() {
        let release = release_of(json!("é".repeat(500))).unwrap();
        assert_eq!(release.chars().count(), MAX_RELEASE_CHARS);
    }

    #[test]
    fn test_parse_and_enrich_attributes_openai() {
        // Create a span with OpenAI-style attributes with conversation history and tool calls
        let attributes = HashMap::from([
            ("gen_ai.system".to_string(), json!("OpenAI")),
            ("gen_ai.request.model".to_string(), json!("gpt-4.1-nano")),
            (
                "gen_ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            // First message - user question
            ("gen_ai.prompt.0.role".to_string(), json!("user")),
            (
                "gen_ai.prompt.0.content".to_string(),
                json!("What is the weather and current time in San Francisco?"),
            ),
            // Second message - assistant with tool call
            ("gen_ai.prompt.1.role".to_string(), json!("assistant")),
            (
                "gen_ai.prompt.1.tool_calls.0.id".to_string(),
                json!("call_1"),
            ),
            (
                "gen_ai.prompt.1.tool_calls.0.name".to_string(),
                json!("get_weather"),
            ),
            (
                "gen_ai.prompt.1.tool_calls.0.arguments".to_string(),
                json!("{\"location\": \"San Francisco, CA\"}"),
            ),
            // Third message - tool response
            ("gen_ai.prompt.2.role".to_string(), json!("tool")),
            (
                "gen_ai.prompt.2.content".to_string(),
                json!("Sunny and 65 degrees Fahrenheit"),
            ),
            ("gen_ai.prompt.2.tool_call_id".to_string(), json!("call_1")),
            // Completion - assistant with another tool call
            ("gen_ai.completion.0.role".to_string(), json!("assistant")),
            (
                "gen_ai.completion.0.finish_reason".to_string(),
                json!("tool_calls"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.id".to_string(),
                json!("call_vqQRzJX8Csv19WyJucQnOUJH"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.name".to_string(),
                json!("get_time"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.arguments".to_string(),
                json!("{\"location\":\"San Francisco, CA\"}"),
            ),
            // Token usage
            ("gen_ai.usage.prompt_tokens".to_string(), json!(173)),
            ("gen_ai.usage.completion_tokens".to_string(), json!(17)),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "openai.chat".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Verify initial state
        assert!(span.input.is_none());
        assert!(span.output.is_none());
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.0.content")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.name")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name")
                .is_some()
        );

        // Apply transformations
        span.parse_and_enrich_attributes();

        // Verify input is correctly parsed - should have 3 messages
        assert!(span.input.is_some());
        let input = span.input.as_ref().unwrap();
        let input_messages: Vec<ChatMessage> = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(input_messages.len(), 3);

        // First message: user question
        assert_eq!(input_messages[0].role, "user");
        match &input_messages[0].content {
            ChatMessageContent::Text(text) => {
                assert_eq!(
                    text,
                    "What is the weather and current time in San Francisco?"
                );
            }
            _ => panic!("Expected text content for user message"),
        }

        // Second message: assistant with tool call
        assert_eq!(input_messages[1].role, "assistant");
        match &input_messages[1].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                match &parts[0] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_weather");
                        assert_eq!(tool_call.id, Some("call_1".to_string()));
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("San Francisco, CA"));
                    }
                    _ => panic!("Expected tool call"),
                }
            }
            _ => panic!("Expected content part list for assistant message"),
        }

        // Third message: tool response
        assert_eq!(input_messages[2].role, "tool");
        assert_eq!(input_messages[2].tool_call_id, Some("call_1".to_string()));
        match &input_messages[2].content {
            ChatMessageContent::Text(text) => {
                assert_eq!(text, "Sunny and 65 degrees Fahrenheit");
            }
            _ => panic!("Expected text content for tool message"),
        }

        // Verify output is correctly parsed - should have 1 message
        assert!(span.output.is_some());
        let output = span.output.as_ref().unwrap();
        let output_messages: Vec<ChatMessage> = serde_json::from_value(output.clone()).unwrap();
        assert_eq!(output_messages.len(), 1);

        // Output message: assistant with tool call
        assert_eq!(output_messages[0].role, "assistant");
        match &output_messages[0].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                match &parts[0] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_time");
                        assert_eq!(
                            tool_call.id,
                            Some("call_vqQRzJX8Csv19WyJucQnOUJH".to_string())
                        );
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("San Francisco, CA"));
                    }
                    _ => panic!("Expected tool call"),
                }
            }
            _ => panic!("Expected content part list for assistant output"),
        }

        // Verify that tool call attributes are preserved
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.name"),
            Some(&json!("get_weather"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.id"),
            Some(&json!("call_1"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.arguments"),
            Some(&json!("{\"location\": \"San Francisco, CA\"}"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name"),
            Some(&json!("get_time"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.id"),
            Some(&json!("call_vqQRzJX8Csv19WyJucQnOUJH"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.arguments"),
            Some(&json!("{\"location\":\"San Francisco, CA\"}"))
        );

        // Verify that other attributes are preserved
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.system"),
            Some(&json!("OpenAI"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.request.model"),
            Some(&json!("gpt-4.1-nano"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.response.model"),
            Some(&json!("gpt-4.1-nano-2025-04-14"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.finish_reason"),
            Some(&json!("tool_calls"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.prompt_tokens"),
            Some(&json!(173))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.completion_tokens"),
            Some(&json!(17))
        );
    }

    #[test]
    fn test_parse_and_enrich_attributes_langchain() {
        // Create a span with LangChain-style attributes with conversation history and tool calls
        // This is based on real span data from the logs
        let attributes = HashMap::from([
            (
                "lmnr.span.path".to_string(),
                json!([
                    "integration/0150_langchain_tool_calls_with_history",
                    "ChatOpenAI.chat"
                ]),
            ),
            (
                "lmnr.span.ids_path".to_string(),
                json!([
                    "00000000-0000-0000-f961-aebceb94f98a",
                    "00000000-0000-0000-46eb-a5ee110c65db"
                ]),
            ),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("python"),
            ),
            ("lmnr.span.sdk_version".to_string(), json!("0.6.16")),
            (
                "lmnr.span.language_version".to_string(),
                json!("python@3.13"),
            ),
            (
                "lmnr.association.properties.ls_provider".to_string(),
                json!("openai"),
            ),
            (
                "lmnr.association.properties.ls_model_name".to_string(),
                json!("gpt-4.1-nano"),
            ),
            (
                "lmnr.association.properties.ls_model_type".to_string(),
                json!("chat"),
            ),
            ("gen_ai.system".to_string(), json!("Langchain")),
            ("llm.request.type".to_string(), json!("chat")),
            ("gen_ai.request.model".to_string(), json!("gpt-4.1-nano")),
            (
                "llm.request.functions.0.name".to_string(),
                json!("get_weather"),
            ),
            (
                "llm.request.functions.0.parameters".to_string(),
                json!(
                    "{\"properties\": {\"location\": {\"type\": \"string\"}}, \"required\": [\"location\"], \"type\": \"object\"}"
                ),
            ),
            (
                "llm.request.functions.1.name".to_string(),
                json!("get_time"),
            ),
            (
                "llm.request.functions.1.parameters".to_string(),
                json!(
                    "{\"properties\": {\"location\": {\"type\": \"string\"}}, \"required\": [\"location\"], \"type\": \"object\"}"
                ),
            ),
            (
                "llm.request.functions.2.name".to_string(),
                json!("get_city_population"),
            ),
            (
                "llm.request.functions.2.parameters".to_string(),
                json!(
                    "{\"properties\": {\"location\": {\"type\": \"string\"}}, \"required\": [\"location\"], \"type\": \"object\"}"
                ),
            ),
            // First message - user question
            ("gen_ai.prompt.0.role".to_string(), json!("user")),
            (
                "gen_ai.prompt.0.content".to_string(),
                json!("What is the weather and current time in San Francisco?"),
            ),
            // Second message - assistant with tool call
            ("gen_ai.prompt.1.role".to_string(), json!("assistant")),
            (
                "gen_ai.prompt.1.tool_calls.0.id".to_string(),
                json!("call_1"),
            ),
            (
                "gen_ai.prompt.1.tool_calls.0.name".to_string(),
                json!("get_weather"),
            ),
            (
                "gen_ai.prompt.1.tool_calls.0.arguments".to_string(),
                json!("{\"location\": \"San Francisco, CA\"}"),
            ),
            // Third message - tool response
            ("gen_ai.prompt.2.role".to_string(), json!("tool")),
            (
                "gen_ai.prompt.2.content".to_string(),
                json!("Sunny and 65 degrees Fahrenheit"),
            ),
            ("gen_ai.prompt.2.tool_call_id".to_string(), json!("call_1")),
            // Response metadata
            (
                "gen_ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            (
                "gen_ai.response.id".to_string(),
                json!("chatcmpl-BpaSv7Z7XDi3F3egHJXBxKPJIVxqg"),
            ),
            // Completion - assistant with another tool call
            ("gen_ai.completion.0.content".to_string(), json!("")),
            (
                "gen_ai.completion.0.finish_reason".to_string(),
                json!("tool_calls"),
            ),
            ("gen_ai.completion.0.role".to_string(), json!("assistant")),
            (
                "gen_ai.completion.0.tool_calls.0.id".to_string(),
                json!("call_TCZXJQAoVZoeGRcTwN6I7rh1"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.name".to_string(),
                json!("get_time"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.arguments".to_string(),
                json!("{\"location\": \"San Francisco, CA\"}"),
            ),
            // Token usage
            ("gen_ai.usage.prompt_tokens".to_string(), json!(108)),
            ("gen_ai.usage.completion_tokens".to_string(), json!(17)),
            ("llm.usage.total_tokens".to_string(), json!(125)),
            ("gen_ai.usage.cache_read_input_tokens".to_string(), json!(0)),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: Some(Uuid::new_v4()),
            name: "ChatOpenAI.chat".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Verify initial state
        assert!(span.input.is_none());
        assert!(span.output.is_none());
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.0.content")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.name")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name")
                .is_some()
        );

        // Apply transformations
        span.parse_and_enrich_attributes();

        // Verify input is correctly parsed - should have 3 messages
        assert!(span.input.is_some());
        let input = span.input.as_ref().unwrap();
        let input_messages: Vec<ChatMessage> = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(input_messages.len(), 3);

        // First message: user question
        assert_eq!(input_messages[0].role, "user");
        match &input_messages[0].content {
            ChatMessageContent::Text(text) => {
                assert_eq!(
                    text,
                    "What is the weather and current time in San Francisco?"
                );
            }
            _ => panic!("Expected text content for user message"),
        }

        // Second message: assistant with tool call
        assert_eq!(input_messages[1].role, "assistant");
        match &input_messages[1].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                match &parts[0] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_weather");
                        assert_eq!(tool_call.id, Some("call_1".to_string()));
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("San Francisco, CA"));
                    }
                    _ => panic!("Expected tool call"),
                }
            }
            _ => panic!("Expected content part list for assistant message"),
        }

        // Third message: tool response
        assert_eq!(input_messages[2].role, "tool");
        assert_eq!(input_messages[2].tool_call_id, Some("call_1".to_string()));
        match &input_messages[2].content {
            ChatMessageContent::Text(text) => {
                assert_eq!(text, "Sunny and 65 degrees Fahrenheit");
            }
            _ => panic!("Expected text content for tool message"),
        }

        // Verify output is correctly parsed - should have 1 message
        assert!(span.output.is_some());
        let output = span.output.as_ref().unwrap();
        let output_messages: Vec<ChatMessage> = serde_json::from_value(output.clone()).unwrap();
        assert_eq!(output_messages.len(), 1);

        // Output message: assistant with tool call
        assert_eq!(output_messages[0].role, "assistant");
        match &output_messages[0].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                match &parts[0] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_time");
                        assert_eq!(
                            tool_call.id,
                            Some("call_TCZXJQAoVZoeGRcTwN6I7rh1".to_string())
                        );
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("San Francisco, CA"));
                    }
                    _ => panic!("Expected tool call"),
                }
            }
            _ => panic!("Expected content part list for assistant output"),
        }

        // Verify that tool call attributes are preserved
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.name"),
            Some(&json!("get_weather"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.id"),
            Some(&json!("call_1"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.1.tool_calls.0.arguments"),
            Some(&json!("{\"location\": \"San Francisco, CA\"}"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name"),
            Some(&json!("get_time"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.id"),
            Some(&json!("call_TCZXJQAoVZoeGRcTwN6I7rh1"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.arguments"),
            Some(&json!("{\"location\": \"San Francisco, CA\"}"))
        );

        // Verify that LangChain-specific attributes are preserved
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.system"),
            Some(&json!("Langchain"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.request.model"),
            Some(&json!("gpt-4.1-nano"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.response.model"),
            Some(&json!("gpt-4.1-nano-2025-04-14"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.response.id"),
            Some(&json!("chatcmpl-BpaSv7Z7XDi3F3egHJXBxKPJIVxqg"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.finish_reason"),
            Some(&json!("tool_calls"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.prompt_tokens"),
            Some(&json!(108))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.completion_tokens"),
            Some(&json!(17))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("llm.usage.total_tokens"),
            Some(&json!(125))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.cache_read_input_tokens"),
            Some(&json!(0))
        );

        // Verify LangChain-specific attributes are preserved
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("lmnr.association.properties.ls_provider"),
            Some(&json!("openai"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("lmnr.association.properties.ls_model_name"),
            Some(&json!("gpt-4.1-nano"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("lmnr.association.properties.ls_model_type"),
            Some(&json!("chat"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("llm.request.type"),
            Some(&json!("chat"))
        );

        // Verify function metadata is preserved
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("llm.request.functions.0.name"),
            Some(&json!("get_weather"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("llm.request.functions.1.name"),
            Some(&json!("get_time"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("llm.request.functions.2.name"),
            Some(&json!("get_city_population"))
        );

        // Verify path and ids_path are preserved
        assert_eq!(
            span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!([
                "integration/0150_langchain_tool_calls_with_history",
                "ChatOpenAI.chat"
            ]))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("lmnr.span.ids_path"),
            Some(&json!([
                "00000000-0000-0000-f961-aebceb94f98a",
                "00000000-0000-0000-46eb-a5ee110c65db"
            ]))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("lmnr.span.instrumentation_source"),
            Some(&json!("python"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("lmnr.span.sdk_version"),
            Some(&json!("0.6.16"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("lmnr.span.language_version"),
            Some(&json!("python@3.13"))
        );
    }

    #[test]
    fn test_parse_and_enrich_attributes_ai_sdk() {
        // AI SDK creates two spans: parent (ai.generateText) and child (ai.generateText.doGenerate)
        // This test verifies both spans and their parent-child relationship

        let parent_span_id = Uuid::new_v4();
        let child_span_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();

        // Create parent span (ai.generateText) - has DEFAULT span type
        let parent_attributes = HashMap::from([
            ("operation.name".to_string(), json!("ai.generateText")),
            ("ai.operationId".to_string(), json!("ai.generateText")),
            ("ai.model.provider".to_string(), json!("openai.chat")),
            ("ai.model.id".to_string(), json!("gpt-4.1-nano")),
            ("ai.settings.maxRetries".to_string(), json!(2)),
            (
                "ai.prompt".to_string(),
                Value::String(
                    json!({
                        "system": "You are a helpful assistant.",
                        "messages": [
                            {
                                "role": "user",
                                "content": [{"type": "text", "text": "What is the weather in SF?"}]
                            }
                        ]
                    })
                    .to_string(),
                ),
            ),
            ("ai.settings.maxSteps".to_string(), json!(1)),
            (
                "lmnr.span.ids_path".to_string(),
                json!([parent_span_id.to_string()]),
            ),
            ("lmnr.span.path".to_string(), json!(["ai.generateText"])),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("javascript"),
            ),
            ("lmnr.span.sdk_version".to_string(), json!("0.6.13")),
            (
                "lmnr.span.language_version".to_string(),
                json!("node@23.3.0"),
            ),
            ("ai.response.finishReason".to_string(), json!("tool-calls")),
            (
                "ai.response.toolCalls".to_string(),
                Value::String(
                    json!([
                        {
                            "toolCallType": "function",
                            "toolCallId": "call_akUJWoAUcWDcvNJzcZx3MzPg",
                            "toolName": "get_weather",
                            "args": "{\"location\":\"San Francisco, CA\"}"
                        }
                    ])
                    .to_string(),
                ),
            ),
            ("ai.usage.promptTokens".to_string(), json!(108)),
            ("ai.usage.completionTokens".to_string(), json!(17)),
        ]);

        let mut parent_span = Span {
            span_id: parent_span_id,
            project_id: Uuid::new_v4(),
            trace_id,
            parent_span_id: None,
            name: "ai.generateText".to_string(),
            attributes: SpanAttributes::new(parent_attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Create child span (ai.generateText.doGenerate) - has LLM span type
        let child_attributes = HashMap::from([
            (
                "operation.name".to_string(),
                json!("ai.generateText.doGenerate"),
            ),
            (
                "ai.operationId".to_string(),
                json!("ai.generateText.doGenerate"),
            ),
            ("ai.model.provider".to_string(), json!("openai.chat")),
            ("ai.model.id".to_string(), json!("gpt-4.1-nano")),
            ("ai.settings.maxRetries".to_string(), json!(2)),
            ("ai.prompt.format".to_string(), json!("messages")),
            (
                "ai.prompt.messages".to_string(),
                Value::String(
                    json!([
                        {"role":"system","content":"You are a helpful assistant."},
                        {"role":"user","content":[{"type":"text","text":"What is the weather in SF?"}]}
                    ])
                    .to_string(),
                ),
            ),
            (
                "ai.prompt.tools".to_string(),
                json!([
                    Value::String(
                        json!({
                            "type":"function",
                            "name":"get_weather",
                            "description":"Get the weather in a given location",
                            "parameters":{
                                "type":"object",
                                "properties":{"location":{"type":"string","description":"The city and state, e.g. San Francisco, CA"}},
                                "required":["location"],
                                "additionalProperties":false,
                                "$schema":"http://json-schema.org/draft-07/schema#"
                            }
                        })
                        .to_string()
                    ),
                    Value::String(
                        json!({
                            "type":"function",
                            "name":"get_time",
                            "description":"Get the time in a given location",
                            "parameters":{
                                "type":"object",
                                "properties":{"location":{"type":"string","description":"The city and state, e.g. San Francisco, CA"}},
                                "required":["location"],
                                "additionalProperties":false,
                                "$schema":"http://json-schema.org/draft-07/schema#"
                            }
                        })
                            .to_string(),
                        ),
                    ])
            ),
            (
                "ai.prompt.toolChoice".to_string(),
                json!("{\"type\":\"auto\"}"),
            ),
            ("gen_ai.system".to_string(), json!("openai.chat")),
            ("gen_ai.request.model".to_string(), json!("gpt-4.1-nano")),
            (
                "lmnr.span.ids_path".to_string(),
                json!([parent_span_id.to_string(), child_span_id.to_string()]),
            ),
            (
                "lmnr.span.path".to_string(),
                json!(["ai.generateText", "ai.generateText.doGenerate"]),
            ),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("javascript"),
            ),
            ("lmnr.span.sdk_version".to_string(), json!("0.6.13")),
            (
                "lmnr.span.language_version".to_string(),
                json!("node@23.3.0"),
            ),
            ("ai.response.finishReason".to_string(), json!("tool-calls")),
            (
                "ai.response.toolCalls".to_string(),
                Value::String(
                    json!([
                        {
                            "toolCallType":"function",
                            "toolCallId":"call_akUJWoAUcWDcvNJzcZx3MzPg",
                            "toolName":"get_weather",
                            "args":"{\"location\":\"San Francisco, CA\"}"
                        }
                    ])
                    .to_string(),
                ),
            ),
            (
                "ai.response.id".to_string(),
                json!("chatcmpl-BpafAvtYoJBBUQpui72D8vHSt8CDp"),
            ),
            (
                "ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            (
                "ai.response.timestamp".to_string(),
                json!("2025-07-04T13:22:40.000Z"),
            ),
            ("ai.usage.promptTokens".to_string(), json!(108)),
            ("ai.usage.completionTokens".to_string(), json!(17)),
            (
                "gen_ai.response.finish_reasons".to_string(),
                json!(["tool-calls"]),
            ),
            (
                "gen_ai.response.id".to_string(),
                json!("chatcmpl-BpafAvtYoJBBUQpui72D8vHSt8CDp"),
            ),
            (
                "gen_ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            ("gen_ai.usage.input_tokens".to_string(), json!(108)),
            ("gen_ai.usage.output_tokens".to_string(), json!(17)),
        ]);

        let mut child_span = Span {
            span_id: child_span_id,
            project_id: Uuid::new_v4(),
            trace_id,
            parent_span_id: Some(parent_span_id),
            name: "ai.generateText.doGenerate".to_string(),
            attributes: SpanAttributes::new(child_attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Verify initial span relationships and structure
        assert_eq!(parent_span.parent_span_id, None);
        assert_eq!(child_span.parent_span_id, Some(parent_span_id));
        assert_eq!(parent_span.trace_id, child_span.trace_id);
        assert_eq!(parent_span.span_type, SpanType::Default);
        assert_eq!(child_span.span_type, SpanType::LLM);

        // Verify initial path and ids_path
        assert_eq!(
            parent_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText"]))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([parent_span_id.to_string()]))
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText", "ai.generateText.doGenerate"]))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([
                parent_span_id.to_string(),
                child_span_id.to_string()
            ]))
        );

        // Verify initial state - no input/output yet
        assert!(parent_span.input.is_none());
        assert!(parent_span.output.is_none());
        assert!(child_span.input.is_none());
        assert!(child_span.output.is_none());

        // Apply transformations to both spans
        parent_span.parse_and_enrich_attributes();
        child_span.parse_and_enrich_attributes();

        // The wrapper span repeats the doGenerate child's prompt and response, so its
        // content is dropped rather than parsed into input/output.
        assert!(parent_span.input.is_none());
        assert!(parent_span.output.is_none());
        for key in AISDK_WRAPPER_CONTENT_ATTRIBUTES {
            assert!(!parent_span.attributes.raw_attributes.contains_key(*key));
        }
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("ai.response.finishReason"),
            Some(&json!("tool-calls"))
        );
        assert_eq!(parent_span.name, "ai.generateText");

        // Verify child span parsing (ai.generateText.doGenerate)
        assert!(child_span.input.is_some());
        assert!(child_span.output.is_some());

        let child_input = child_span.input.as_ref().unwrap();
        let child_input_messages: Vec<ChatMessage> =
            serde_json::from_value(child_input.clone()).unwrap();
        assert_eq!(child_input_messages.len(), 2);

        // Child input should match parent input
        assert_eq!(child_input_messages[0].role, "system");
        assert_eq!(child_input_messages[1].role, "user");

        // Verify child span output (tool call)
        let child_output = child_span.output.as_ref().unwrap();
        let child_output_messages: Vec<ChatMessage> =
            serde_json::from_value(child_output.clone()).unwrap();
        assert_eq!(child_output_messages.len(), 1);

        assert_eq!(child_output_messages[0].role, "assistant");
        match &child_output_messages[0].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                match &parts[0] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_weather");
                        assert_eq!(
                            tool_call.id,
                            Some("call_akUJWoAUcWDcvNJzcZx3MzPg".to_string())
                        );
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("San Francisco, CA"));
                    }
                    _ => panic!("Expected tool call"),
                }
            }
            _ => panic!("Expected content part list for child output"),
        }

        // Verify that AI SDK tool definitions are CONVERTED from strings to objects
        assert!(
            child_span
                .attributes
                .raw_attributes
                .contains_key("ai.prompt.tools")
        );
        let tools = child_span
            .attributes
            .raw_attributes
            .get("ai.prompt.tools")
            .unwrap();
        if let serde_json::Value::Array(tools_array) = tools {
            assert_eq!(tools_array.len(), 2);
            // First tool should be parsed as object, not string
            assert!(tools_array[0].is_object());
            assert_eq!(tools_array[0].get("name").unwrap(), &json!("get_weather"));
            assert_eq!(tools_array[0].get("type").unwrap(), &json!("function"));
            assert!(tools_array[1].is_object());
            assert_eq!(tools_array[1].get("name").unwrap(), &json!("get_time"));
            assert_eq!(tools_array[1].get("type").unwrap(), &json!("function"));
        } else {
            panic!("Expected tools to be an array");
        }

        // Note: AI SDK tool conversion from strings to objects happens in prepare_span_db_values, not here

        // Verify that important attributes are preserved
        assert_eq!(
            parent_span.attributes.raw_attributes.get("operation.name"),
            Some(&json!("ai.generateText"))
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("operation.name"),
            Some(&json!("ai.generateText.doGenerate"))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("ai.model.provider"),
            Some(&json!("openai.chat"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("ai.model.provider"),
            Some(&json!("openai.chat"))
        );
        assert_eq!(
            parent_span.attributes.raw_attributes.get("ai.model.id"),
            Some(&json!("gpt-4.1-nano"))
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("ai.model.id"),
            Some(&json!("gpt-4.1-nano"))
        );

        // Verify path and ids_path are preserved
        assert_eq!(
            parent_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText"]))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([parent_span_id.to_string()]))
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText", "ai.generateText.doGenerate"]))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([
                parent_span_id.to_string(),
                child_span_id.to_string()
            ]))
        );

        // Verify token usage attributes
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("ai.usage.promptTokens"),
            Some(&json!(108))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("ai.usage.completionTokens"),
            Some(&json!(17))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("ai.usage.promptTokens"),
            Some(&json!(108))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("ai.usage.completionTokens"),
            Some(&json!(17))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("gen_ai.usage.input_tokens"),
            Some(&json!(108))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("gen_ai.usage.output_tokens"),
            Some(&json!(17))
        );

        // Verify response attributes
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("ai.response.finishReason"),
            Some(&json!("tool-calls"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("ai.response.finishReason"),
            Some(&json!("tool-calls"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("gen_ai.response.id"),
            Some(&json!("chatcmpl-BpafAvtYoJBBUQpui72D8vHSt8CDp"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("gen_ai.response.model"),
            Some(&json!("gpt-4.1-nano-2025-04-14"))
        );

        // Verify instrumentation metadata
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.instrumentation_source"),
            Some(&json!("javascript"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.instrumentation_source"),
            Some(&json!("javascript"))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.sdk_version"),
            Some(&json!("0.6.13"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.sdk_version"),
            Some(&json!("0.6.13"))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.language_version"),
            Some(&json!("node@23.3.0"))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.language_version"),
            Some(&json!("node@23.3.0"))
        );

        // Verify GenAI attributes are only on the LLM span
        assert!(
            parent_span
                .attributes
                .raw_attributes
                .get("gen_ai.system")
                .is_none()
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("gen_ai.system"),
            Some(&json!("openai.chat"))
        );
        assert!(
            parent_span
                .attributes
                .raw_attributes
                .get("gen_ai.request.model")
                .is_none()
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("gen_ai.request.model"),
            Some(&json!("gpt-4.1-nano"))
        );
    }

    #[test]
    fn test_aisdk_tool_results_v4() {
        test_aisdk_tool_results(true);
    }

    #[test]
    fn test_aisdk_tool_results_v5() {
        test_aisdk_tool_results(false);
    }

    fn test_aisdk_tool_results(is_v4: bool) {
        let parent_span_id = Uuid::new_v4();
        let child_span_id = Uuid::new_v4();
        let trace_id = Uuid::new_v4();
        let output_key = if is_v4 { "result" } else { "output" };
        let input_key = if is_v4 { "args" } else { "input" };

        // Create parent span (ai.generateText) - has DEFAULT span type
        let parent_attributes = HashMap::from([
            ("operation.name".to_string(), json!("ai.generateText")),
            ("ai.operationId".to_string(), json!("ai.generateText")),
            ("ai.model.provider".to_string(), json!("openai.chat")),
            ("ai.model.id".to_string(), json!("gpt-4.1-nano")),
            ("ai.settings.maxRetries".to_string(), json!(2)),
            (
                "ai.prompt".to_string(),
                Value::String(
                    json!({
                        "system":"You are a helpful assistant.",
                        "messages":[
                            {"role":"user","content":"What is the weather and time in SF?"},
                            {"role":"assistant","content":[
                                {"type":"tool-call","toolCallId":"call_9oYyi7pB9xSW5ceOmcWnERiS","toolName":"get_weather",input_key:{"location":"San Francisco, CA"}},
                                {"type":"tool-call","toolCallId":"call_K9NDZ4DGgxbiy4HIL5IDNjiS","toolName":"get_time",input_key:{"location":"San Francisco, CA"}}
                            ]},
                            {"role":"tool","content":[
                                {"type":"tool-result","toolCallId":"call_9oYyi7pB9xSW5ceOmcWnERiS","toolName":"get_weather",output_key:"Sunny as always!"},
                                {"type":"tool-result","toolCallId":"call_K9NDZ4DGgxbiy4HIL5IDNjiS","toolName":"get_time",output_key:"12:00 PM"}
                            ]}
                        ]
                    }).to_string(),
                ),
            ),
            ("ai.settings.maxSteps".to_string(), json!(1)),
            (
                "lmnr.span.ids_path".to_string(),
                json!([parent_span_id.to_string()]),
            ),
            ("lmnr.span.path".to_string(), json!(["ai.generateText"])),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("javascript"),
            ),
            ("lmnr.span.sdk_version".to_string(), json!("0.6.13")),
            (
                "lmnr.span.language_version".to_string(),
                json!("node@23.3.0"),
            ),
            ("ai.response.finishReason".to_string(), json!("tool-calls")),
            (
                "ai.response.toolCalls".to_string(),
                Value::String(
                    json!([
                        {
                            "toolCallType": "function",
                            "toolCallId": "call_akUJWoAUcWDcvNJzcZx3MzPg",
                            "toolName": "get_weather",
                            "args": "{\"location\":\"San Francisco, CA\"}"
                        }
                    ])
                    .to_string(),
                ),
            ),
            ("ai.usage.promptTokens".to_string(), json!(108)),
            ("ai.usage.completionTokens".to_string(), json!(17)),
        ]);

        let mut parent_span = Span {
            span_id: parent_span_id,
            project_id: Uuid::new_v4(),
            trace_id,
            parent_span_id: None,
            name: "ai.generateText".to_string(),
            attributes: SpanAttributes::new(parent_attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Create child span (ai.generateText.doGenerate) - has LLM span type
        let child_attributes = HashMap::from([
            (
                "operation.name".to_string(),
                json!("ai.generateText.doGenerate"),
            ),
            (
                "ai.operationId".to_string(),
                json!("ai.generateText.doGenerate"),
            ),
            ("ai.model.provider".to_string(), json!("openai.chat")),
            ("ai.model.id".to_string(), json!("gpt-4.1-nano")),
            ("ai.settings.maxRetries".to_string(), json!(2)),
            ("ai.prompt.format".to_string(), json!("messages")),
            (
                "ai.prompt.messages".to_string(),
                Value::String(
                    Value::Array(vec![
                        json!({"role":"system","content":"You are a helpful assistant."}),
                        json!({"role":"user","content":[{"type":"text","text":"What is the weather and time in SF?"}]}),
                        json!({"role":"assistant","content":[
                            {"type":"tool-call","toolCallId":"call_D2fRbvPAs1s4C9fd60l9diSk","toolName":"get_weather",input_key:{"location":"San Francisco, CA"}},
                            {"type":"tool-call","toolCallId":"call_mB9nVqiW5NlbtFtBi06Gzr5F","toolName":"get_time",input_key:{"location":"San Francisco, CA"}}
                        ]}),
                        json!({"role":"tool","content":[
                            {"type":"tool-result","toolCallId":"call_D2fRbvPAs1s4C9fd60l9diSk","toolName":"get_weather",output_key:"Sunny as always!"},
                            {"type":"tool-result","toolCallId":"call_mB9nVqiW5NlbtFtBi06Gzr5F","toolName":"get_time",output_key:"12:00 PM"}]})
                    ])
                    .to_string()
                ),
            ),
            (
                "ai.prompt.tools".to_string(),
                json!([
                    Value::String(
                        json!({
                            "type":"function",
                            "name":"get_weather",
                            "description":"Get the weather in a given location",
                            "parameters":{
                                "type":"object",
                                "properties":{"location":{"type":"string","description":"The city and state, e.g. San Francisco, CA"}},
                                "required":["location"],
                                "additionalProperties":false,
                                "$schema":"http://json-schema.org/draft-07/schema#"
                            }
                        })
                        .to_string()
                    ),
                    Value::String(
                        json!({
                            "type":"function",
                            "name":"get_time",
                            "description":"Get the time in a given location",
                            "parameters":{
                                "type":"object",
                                "properties":{"location":{"type":"string","description":"The city and state, e.g. San Francisco, CA"}},
                                "required":["location"],
                                "additionalProperties":false,
                                "$schema":"http://json-schema.org/draft-07/schema#"
                            }
                        })
                            .to_string(),
                        ),
                    ])
            ),
            (
                "ai.prompt.toolChoice".to_string(),
                json!("{\"type\":\"auto\"}"),
            ),
            ("gen_ai.system".to_string(), json!("openai.chat")),
            ("gen_ai.request.model".to_string(), json!("gpt-4.1-nano")),
            (
                "lmnr.span.ids_path".to_string(),
                json!([parent_span_id.to_string(), child_span_id.to_string()]),
            ),
            (
                "lmnr.span.path".to_string(),
                json!(["ai.generateText", "ai.generateText.doGenerate"]),
            ),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("javascript"),
            ),
            ("lmnr.span.sdk_version".to_string(), json!("0.6.13")),
            (
                "lmnr.span.language_version".to_string(),
                json!("node@23.3.0"),
            ),
            ("ai.response.finishReason".to_string(), json!("tool-calls")),
            (
                "ai.response.toolCalls".to_string(),
                Value::String(
                    json!([
                        {
                            "toolCallType":"function",
                            "toolCallId":"call_akUJWoAUcWDcvNJzcZx3MzPg",
                            "toolName":"get_weather",
                            "args":"{\"location\":\"San Francisco, CA\"}"
                        }
                    ])
                    .to_string(),
                ),
            ),
            (
                "ai.response.id".to_string(),
                json!("chatcmpl-BpafAvtYoJBBUQpui72D8vHSt8CDp"),
            ),
            (
                "ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            (
                "ai.response.timestamp".to_string(),
                json!("2025-07-04T13:22:40.000Z"),
            ),
            ("ai.usage.promptTokens".to_string(), json!(108)),
            ("ai.usage.completionTokens".to_string(), json!(17)),
            (
                "gen_ai.response.finish_reasons".to_string(),
                json!(["tool-calls"]),
            ),
            (
                "gen_ai.response.id".to_string(),
                json!("chatcmpl-BpafAvtYoJBBUQpui72D8vHSt8CDp"),
            ),
            (
                "gen_ai.response.model".to_string(),
                json!("gpt-4.1-nano-2025-04-14"),
            ),
            ("gen_ai.usage.input_tokens".to_string(), json!(108)),
            ("gen_ai.usage.output_tokens".to_string(), json!(17)),
        ]);

        let mut child_span = Span {
            span_id: child_span_id,
            project_id: Uuid::new_v4(),
            trace_id,
            parent_span_id: Some(parent_span_id),
            name: "ai.generateText.doGenerate".to_string(),
            attributes: SpanAttributes::new(child_attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Verify initial span relationships and structure
        assert_eq!(parent_span.parent_span_id, None);
        assert_eq!(child_span.parent_span_id, Some(parent_span_id));
        assert_eq!(parent_span.trace_id, child_span.trace_id);
        assert_eq!(parent_span.span_type, SpanType::Default);
        assert_eq!(child_span.span_type, SpanType::LLM);

        // Verify initial path and ids_path
        assert_eq!(
            parent_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText"]))
        );
        assert_eq!(
            parent_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([parent_span_id.to_string()]))
        );
        assert_eq!(
            child_span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["ai.generateText", "ai.generateText.doGenerate"]))
        );
        assert_eq!(
            child_span
                .attributes
                .raw_attributes
                .get("lmnr.span.ids_path"),
            Some(&json!([
                parent_span_id.to_string(),
                child_span_id.to_string()
            ]))
        );

        // Verify initial state - no input/output yet
        assert!(parent_span.input.is_none());
        assert!(parent_span.output.is_none());
        assert!(child_span.input.is_none());
        assert!(child_span.output.is_none());

        // Apply transformations to both spans
        parent_span.parse_and_enrich_attributes();
        child_span.parse_and_enrich_attributes();

        assert!(parent_span.input.is_none());
        assert!(parent_span.output.is_none());

        assert!(child_span.input.is_some());
        assert!(child_span.output.is_some());

        let child_input = child_span.input.as_ref().unwrap();
        let child_input_messages: Vec<ChatMessage> =
            serde_json::from_value(child_input.clone()).unwrap();
        assert_eq!(child_input_messages.len(), 4);

        // Child input should match parent input
        assert_eq!(child_input_messages[0].role, "system");
        assert_eq!(child_input_messages[1].role, "user");
        assert_eq!(child_input_messages[2].role, "assistant");
        assert_eq!(child_input_messages[3].role, "tool");

        let assistant_message = &child_input_messages[2];
        let assistant_message_content = match &assistant_message.content {
            ChatMessageContent::ContentPartList(parts) => parts,
            _ => panic!("Expected content part list for assistant message"),
        };
        assert_eq!(assistant_message_content.len(), 2);

        for part in assistant_message_content {
            match part {
                ChatMessageContentPart::ToolCall(tool_call) => {
                    assert_eq!(
                        tool_call.arguments,
                        Some(json!({"location":"San Francisco, CA"}))
                    );
                }
                _ => panic!("Expected tool call for assistant message"),
            }
        }

        let tool_message = &child_input_messages[3];
        let tool_message_content = match &tool_message.content {
            ChatMessageContent::ContentPartList(parts) => parts,
            _ => panic!("Expected content part list for tool message"),
        };
        assert_eq!(tool_message_content.len(), 2);
        match &tool_message_content[0] {
            ChatMessageContentPart::AISDKToolResult(tool_result) => {
                assert_eq!(tool_result.tool_call_id, "call_D2fRbvPAs1s4C9fd60l9diSk");
                assert_eq!(tool_result.tool_name, "get_weather");
                assert_eq!(tool_result.output, "Sunny as always!");
            }
            _ => panic!("Expected AISDKToolResult for tool message"),
        }
        match &tool_message_content[1] {
            ChatMessageContentPart::AISDKToolResult(tool_result) => {
                assert_eq!(tool_result.tool_call_id, "call_mB9nVqiW5NlbtFtBi06Gzr5F");
                assert_eq!(tool_result.tool_name, "get_time");
                assert_eq!(tool_result.output, "12:00 PM");
            }
            _ => panic!("Expected AISDKToolResult for tool message"),
        }

        // Verify GenAI attributes are only on the LLM span
        assert!(
            parent_span
                .attributes
                .raw_attributes
                .get("gen_ai.system")
                .is_none()
        );
    }

    #[test]
    fn test_parse_tool_calls_preserves_argument_order() {
        // Create attributes with tool call arguments in specific order (z before a)
        let mut attributes = HashMap::new();
        attributes.insert(
            "gen_ai.completion.0.tool_calls.0.name".to_string(),
            json!("test_function"),
        );
        attributes.insert(
            "gen_ai.completion.0.tool_calls.0.id".to_string(),
            json!("call_123"),
        );
        attributes.insert(
            "gen_ai.completion.0.tool_calls.0.arguments".to_string(),
            json!("{\"z\": 3, \"a\": 1}"),
        );

        let prefix = "gen_ai.completion.0";
        let tool_calls = parse_tool_calls(&attributes, prefix);

        assert_eq!(tool_calls.len(), 1);
        let tool_call = &tool_calls[0];

        assert_eq!(tool_call.name, "test_function");
        assert_eq!(tool_call.id, Some("call_123".to_string()));

        // Verify arguments preserve order
        if let Some(arguments) = &tool_call.arguments {
            let arguments_str = serde_json::to_string(arguments).unwrap();
            // The serialized JSON should maintain the original order: z before a
            assert!(
                arguments_str.find("\"z\"").unwrap() < arguments_str.find("\"a\"").unwrap(),
                "Expected 'z' to appear before 'a' in serialized arguments, got: {}",
                arguments_str
            );

            // Also verify the actual values are correct
            assert_eq!(arguments.get("z").unwrap(), &json!(3));
            assert_eq!(arguments.get("a").unwrap(), &json!(1));
        } else {
            panic!("Expected arguments to be present");
        }
    }

    /// This test primarily tests that when the output of the model contains text parts
    /// and tool calls, the text parts are parsed correctly. In contrast, anthropic
    /// instrumentation yields the text block preceding the tool calls as a raw string.
    #[test]
    fn test_parse_and_enrich_attributes_google_genai() {
        let attributes = HashMap::from([
            ("gen_ai.system".to_string(), json!("gemini")),
            (
                "gen_ai.request.model".to_string(),
                json!("gemini-2.5-flash-lite"),
            ),
            (
                "gen_ai.response.model".to_string(),
                json!("gemini-2.5-flash-lite"),
            ),
            (
                "gen_ai.response.id".to_string(),
                json!("F1CwaLjFLfOUxN8PhMGb-Qc"),
            ),
            ("gen_ai.prompt.0.role".to_string(), json!("user")),
            (
                "gen_ai.prompt.0.content".to_string(),
                json!(
                    "[{\"type\":\"text\",\"text\":\"What's the opposite of 'bright'? Also, what is the weather in Tokyo?\"}]"
                ),
            ),
            // This is the important bit. Notice how the output is a list of text parts
            ("gen_ai.completion.0.role".to_string(), json!("model")),
            (
                "gen_ai.completion.0.content".to_string(),
                json!(
                    "[{\"type\":\"text\",\"text\":\"The opposite of 'bright' is 'dim'. I'll go ahead and get the weather in Tokyo for you.\"}]"
                ),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.id".to_string(),
                json!("get_weather"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.name".to_string(),
                json!("get_weather"),
            ),
            (
                "gen_ai.completion.0.tool_calls.0.arguments".to_string(),
                json!("{\"location\":\"Tokyo\"}"),
            ),
            ("gen_ai.usage.input_tokens".to_string(), json!(66)),
            ("gen_ai.usage.output_tokens".to_string(), json!(39)),
            ("llm.usage.total_tokens".to_string(), json!(105)),
            ("llm.request.type".to_string(), json!("completion")),
            ("lmnr.span.sdk_version".to_string(), json!("0.7.8")),
            (
                "lmnr.span.language_version".to_string(),
                json!("python@3.13"),
            ),
            (
                "lmnr.span.instrumentation_source".to_string(),
                json!("python"),
            ),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "gemini.generate_content".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        // Verify initial state
        assert!(span.input.is_none());
        assert!(span.output.is_none());
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.prompt.0.content")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.content")
                .is_some()
        );
        assert!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name")
                .is_some()
        );

        span.parse_and_enrich_attributes();

        assert!(span.input.is_some());
        let input = span.input.as_ref().unwrap();
        let input_messages: Vec<ChatMessage> = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(input_messages.len(), 1);

        assert_eq!(input_messages[0].role, "user");
        match &input_messages[0].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 1);
                let text_part = &parts[0];
                match text_part {
                    ChatMessageContentPart::Text(text) => {
                        assert_eq!(
                            text.text,
                            "What's the opposite of 'bright'? Also, what is the weather in Tokyo?"
                        );
                    }
                    _ => panic!("Expected text content for user message"),
                }
            }
            _ => panic!("Expected content part list for user message"),
        }

        assert!(span.output.is_some());
        let output = span.output.as_ref().unwrap();
        let output_messages: Vec<ChatMessage> = serde_json::from_value(output.clone()).unwrap();
        assert_eq!(output_messages.len(), 1);

        assert_eq!(output_messages[0].role, "model");
        match &output_messages[0].content {
            ChatMessageContent::ContentPartList(parts) => {
                assert_eq!(parts.len(), 2); // text part + tool call part

                // First part should be text
                match &parts[0] {
                    ChatMessageContentPart::Text(text_part) => {
                        assert_eq!(
                            text_part.text,
                            "The opposite of 'bright' is 'dim'. I'll go ahead and get the weather in Tokyo for you."
                        );
                    }
                    _ => panic!("Expected text part as first content part"),
                }

                // Second part should be tool call
                match &parts[1] {
                    ChatMessageContentPart::ToolCall(tool_call) => {
                        assert_eq!(tool_call.name, "get_weather");
                        assert_eq!(tool_call.id, Some("get_weather".to_string()));
                        assert!(tool_call.arguments.is_some());
                        let args = tool_call.arguments.as_ref().unwrap();
                        assert_eq!(args.get("location").unwrap(), &json!("Tokyo"));
                    }
                    _ => panic!("Expected tool call as second content part"),
                }
            }
            _ => panic!("Expected content part list for assistant output"),
        }

        // Verify that tool call attributes are preserved
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.name"),
            Some(&json!("get_weather"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.id"),
            Some(&json!("get_weather"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.completion.0.tool_calls.0.arguments"),
            Some(&json!("{\"location\":\"Tokyo\"}"))
        );

        // Verify that other attributes are preserved
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.system"),
            Some(&json!("gemini"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.request.model"),
            Some(&json!("gemini-2.5-flash-lite"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.response.model"),
            Some(&json!("gemini-2.5-flash-lite"))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("gen_ai.response.id"),
            Some(&json!("F1CwaLjFLfOUxN8PhMGb-Qc"))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.input_tokens"),
            Some(&json!(66))
        );
        assert_eq!(
            span.attributes
                .raw_attributes
                .get("gen_ai.usage.output_tokens"),
            Some(&json!(39))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("llm.usage.total_tokens"),
            Some(&json!(105))
        );
    }

    #[test]
    fn test_normalize_aisdk_stream_attributes() {
        // Simulates a span with newer AI SDK stream.* / aisdk.* attributes.
        // Verifies that tokens, model, provider, and input/output are all extracted correctly.
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("glm-4.5-flash")),
            ("aisdk.model.provider".to_string(), json!("openai.chat")),
            ("stream.usage.inputTokens".to_string(), json!(14)),
            ("stream.usage.outputTokens".to_string(), json!(87)),
            ("stream.usage.cachedInputTokens".to_string(), json!(12)),
            (
                "stream.prompt.messages".to_string(),
                json!("[{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"hello\"}]}]"),
            ),
            ("stream.response.text".to_string(), json!("Hi there!")),
            ("stream.response.toolCalls".to_string(), json!("[]")),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "mastra.stream".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        span.parse_and_enrich_attributes();

        // Token counts should be extracted via gen_ai.usage.* normalization
        let input_tokens = span.attributes.input_tokens();
        assert_eq!(input_tokens.total(), 14);
        assert_eq!(input_tokens.cache_read_tokens, 12);
        assert_eq!(input_tokens.regular_input_tokens, 2);
        assert_eq!(span.attributes.output_tokens(), 87);

        // Model from aisdk.model.id
        assert_eq!(
            span.attributes.request_model(),
            Some("glm-4.5-flash".to_string())
        );

        assert!(span.input.is_some(), "span input should be parsed");

        assert!(span.output.is_some(), "span output should be parsed");

        assert_eq!(
            span.attributes
                .raw_attributes
                .get("stream.usage.inputTokens"),
            Some(&json!(14))
        );
        assert_eq!(
            span.attributes.raw_attributes.get("aisdk.model.provider"),
            Some(&json!("openai.chat"))
        );
    }

    #[test]
    fn test_normalize_aisdk_generate_text_attributes() {
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("generateText.usage.inputTokens".to_string(), json!(50)),
            ("generateText.usage.outputTokens".to_string(), json!(100)),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "ai.generateText".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        span.parse_and_enrich_attributes();

        assert_eq!(span.attributes.input_tokens().total(), 50);
        assert_eq!(span.attributes.output_tokens(), 100);
        assert_eq!(span.attributes.request_model(), Some("gpt-4o".to_string()));
    }

    #[test]
    fn test_normalize_aisdk_does_not_overwrite_existing() {
        // If standard gen_ai.* keys already exist, normalization should NOT overwrite them.
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(50)),
            ("gen_ai.usage.output_tokens".to_string(), json!(200)),
            ("gen_ai.request.model".to_string(), json!("existing-model")),
            ("gen_ai.system".to_string(), json!("existing-provider")),
            // These should be ignored since standard keys already exist
            ("aisdk.model.id".to_string(), json!("overwrite-model")),
            (
                "aisdk.model.provider".to_string(),
                json!("overwrite.provider"),
            ),
            ("stream.usage.inputTokens".to_string(), json!(999)),
            ("stream.usage.outputTokens".to_string(), json!(888)),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_INPUT_TOKENS),
            Some(&json!(50))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_OUTPUT_TOKENS),
            Some(&json!(200))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_REQUEST_MODEL),
            Some(&json!("existing-model"))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_SYSTEM),
            Some(&json!("existing-provider"))
        );
    }

    #[test]
    fn test_normalize_aisdk_no_op_without_aisdk_attributes() {
        // Normalization should be a no-op for spans without any aisdk/stream attributes.
        let attributes = HashMap::from([
            ("gen_ai.system".to_string(), json!("openai")),
            ("gen_ai.usage.input_tokens".to_string(), json!(10)),
            ("gen_ai.usage.output_tokens".to_string(), json!(20)),
        ]);

        let mut attrs = SpanAttributes::new(attributes.clone());
        attrs.normalize_aisdk_attributes();

        assert_eq!(attrs.raw_attributes.len(), attributes.len());
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_INPUT_TOKENS),
            Some(&json!(10))
        );
    }

    #[test]
    fn test_normalize_aisdk_stream_object_prefix() {
        // Verify that streamObject prefix is also detected and normalized.
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("streamObject.usage.inputTokens".to_string(), json!(30)),
            ("streamObject.usage.outputTokens".to_string(), json!(60)),
            (
                "streamObject.prompt.messages".to_string(),
                json!(
                    "[{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"extract data\"}]}]"
                ),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_INPUT_TOKENS),
            Some(&json!(30))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_OUTPUT_TOKENS),
            Some(&json!(60))
        );
        assert!(attrs.raw_attributes.contains_key("ai.prompt.messages"));
    }

    #[test]
    fn test_otel_dotted_cache_tokens_normalize_to_legacy_key() {
        // The frontend reads cache tokens directly off the persisted raw
        // attributes under the legacy key `gen_ai.usage.cache_read_input_tokens`
        // (see `frontend/lib/actions/shared/trace/index.ts`). So for UI display
        // it is not enough that `input_tokens()` falls back — we must also copy
        // the OTel-spec dotted form into the legacy key during normalization.
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(100)),
            (
                "gen_ai.usage.cache_read.input_tokens".to_string(),
                json!(40),
            ),
            (
                "gen_ai.usage.cache_creation.input_tokens".to_string(),
                json!(10),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(40))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_WRITE_INPUT_TOKENS),
            Some(&json!(10))
        );
    }

    #[test]
    fn test_pydantic_details_cache_tokens_normalize_to_legacy_key() {
        // Same as above, but for pydantic_ai's `gen_ai.usage.details.cache_*_tokens`
        // form. Without this normalization, spans from pydantic-ai instrumentation
        // would show cache tokens = 0 in the UI.
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(130213)),
            (
                "gen_ai.usage.details.cache_read_tokens".to_string(),
                json!(128955),
            ),
            (
                "gen_ai.usage.details.cache_write_tokens".to_string(),
                json!(1253),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(128955))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_WRITE_INPUT_TOKENS),
            Some(&json!(1253))
        );

        // Downstream `input_tokens()` reads the canonical legacy keys — verify
        // the computed breakdown matches a realistic Anthropic prompt-cache hit.
        let input_tokens = attrs.input_tokens();
        assert_eq!(input_tokens.cache_read_tokens, 128955);
        assert_eq!(input_tokens.cache_write_tokens, 1253);
        assert_eq!(input_tokens.regular_input_tokens, 5);
        assert_eq!(input_tokens.total(), 130213);
    }

    #[test]
    fn test_legacy_cache_tokens_not_overwritten_by_fallback_keys() {
        // If both legacy and fallback forms are present, legacy wins and is
        // preserved — `normalize_if_absent` must not clobber an existing value.
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(500)),
            (
                "gen_ai.usage.cache_read_input_tokens".to_string(),
                json!(100),
            ),
            (
                "gen_ai.usage.cache_read.input_tokens".to_string(),
                json!(200),
            ),
            (
                "gen_ai.usage.details.cache_read_tokens".to_string(),
                json!(300),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(100))
        );
    }

    #[test]
    fn test_cache_tokens_exceed_total_clips_to_zero() {
        // When cache tokens > total (inconsistent instrumentation), regular_input_tokens
        // should clip to 0 rather than go negative.
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(100)),
            (
                "gen_ai.usage.cache_read_input_tokens".to_string(),
                json!(150),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        let input_tokens = attrs.input_tokens();

        assert_eq!(input_tokens.regular_input_tokens, 0);
        assert_eq!(input_tokens.cache_read_tokens, 150);
        assert_eq!(input_tokens.total(), 150);
    }

    #[test]
    fn test_cache_write_tokens_from_input_token_details() {
        // inputTokenDetails.cacheWriteTokens should map to gen_ai.usage.cache_creation_input_tokens
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("stream.usage.inputTokens".to_string(), json!(100)),
            ("stream.usage.outputTokens".to_string(), json!(50)),
            (
                "stream.usage.inputTokenDetails.cacheWriteTokens".to_string(),
                json!(30),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_WRITE_INPUT_TOKENS),
            Some(&json!(30))
        );
        // cache read should not be set
        assert!(
            !attrs
                .raw_attributes
                .contains_key(GEN_AI_CACHE_READ_INPUT_TOKENS)
        );
    }

    #[test]
    fn test_cached_input_tokens_maps_to_cache_read() {
        // cachedInputTokens should map to gen_ai.usage.cache_read_input_tokens
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("stream.usage.inputTokens".to_string(), json!(100)),
            ("stream.usage.outputTokens".to_string(), json!(50)),
            ("stream.usage.cachedInputTokens".to_string(), json!(40)),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(40))
        );
    }

    #[test]
    fn test_cache_read_tokens_from_input_token_details() {
        // inputTokenDetails.cacheReadTokens should map to gen_ai.usage.cache_read_input_tokens
        // when cachedInputTokens is absent
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("stream.usage.inputTokens".to_string(), json!(100)),
            ("stream.usage.outputTokens".to_string(), json!(50)),
            (
                "stream.usage.inputTokenDetails.cacheReadTokens".to_string(),
                json!(25),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(25))
        );
    }

    #[test]
    fn test_cached_input_tokens_has_precedence_over_cache_read_token_details() {
        // When both cachedInputTokens and inputTokenDetails.cacheReadTokens are present,
        // cachedInputTokens should take precedence because it is normalized first.
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("aisdk.model.provider".to_string(), json!("openai")),
            ("stream.usage.inputTokens".to_string(), json!(100)),
            ("stream.usage.outputTokens".to_string(), json!(50)),
            ("stream.usage.cachedInputTokens".to_string(), json!(40)),
            (
                "stream.usage.inputTokenDetails.cacheReadTokens".to_string(),
                json!(25),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        // cachedInputTokens (40) wins over inputTokenDetails.cacheReadTokens (25)
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(40))
        );
    }

    #[test]
    fn test_all_cache_token_attributes_together() {
        // All three cache token attributes present: cacheWriteTokens, cachedInputTokens,
        // and cacheReadTokens. Verify they all resolve correctly with proper precedence.
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("claude-3-opus")),
            (
                "aisdk.model.provider".to_string(),
                json!("anthropic.messages"),
            ),
            ("generateText.usage.inputTokens".to_string(), json!(200)),
            ("generateText.usage.outputTokens".to_string(), json!(80)),
            (
                "generateText.usage.cachedInputTokens".to_string(),
                json!(60),
            ),
            (
                "generateText.usage.inputTokenDetails.cacheReadTokens".to_string(),
                json!(45),
            ),
            (
                "generateText.usage.inputTokenDetails.cacheWriteTokens".to_string(),
                json!(30),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        // cacheWriteTokens -> gen_ai.usage.cache_creation_input_tokens
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_WRITE_INPUT_TOKENS),
            Some(&json!(30))
        );
        // cachedInputTokens (60) takes precedence over inputTokenDetails.cacheReadTokens (45)
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_READ_INPUT_TOKENS),
            Some(&json!(60))
        );

        // Verify input_tokens() computation uses the normalized values
        let input_tokens = attrs.input_tokens();
        assert_eq!(input_tokens.cache_write_tokens, 30);
        assert_eq!(input_tokens.cache_read_tokens, 60);
        // regular = total - cache_write - cache_read = 200 - 30 - 60 = 110
        assert_eq!(input_tokens.regular_input_tokens, 110);
        assert_eq!(input_tokens.total(), 200);
    }

    #[test]
    fn test_normalize_aisdk_only_model_no_prefix() {
        // Span has aisdk.model.* but no operation-prefixed attributes.
        // Model/provider should still be normalized.
        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("claude-3-opus")),
            (
                "aisdk.model.provider".to_string(),
                json!("anthropic.messages"),
            ),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_REQUEST_MODEL),
            Some(&json!("claude-3-opus"))
        );
        assert!(!attrs.raw_attributes.contains_key(GEN_AI_INPUT_TOKENS));
        assert!(!attrs.raw_attributes.contains_key(GEN_AI_OUTPUT_TOKENS));
    }

    fn make_llm_span(attributes: HashMap<String, Value>) -> Span {
        Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "chat gpt-4o".to_string(),
            attributes: SpanAttributes::new(attributes),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::LLM,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        }
    }

    #[test]
    fn test_parse_gen_ai_semconv_chat_span() {
        // Mirrors pydantic_ai v5 InstrumentationSettings output for a chat-model call.
        // The native `{role, parts: [...]}` shape is preserved end-to-end; the
        // frontend parses it for rendering.
        let input_messages = json!([
            {
                "role": "user",
                "parts": [
                    {"type": "text", "content": "What's the weather in SF?"}
                ]
            }
        ]);
        let output_messages = json!([
            {
                "role": "assistant",
                "parts": [
                    {"type": "text", "content": "Let me check that."},
                    {
                        "type": "tool_call",
                        "id": "call_abc",
                        "name": "get_weather",
                        "arguments": {"location": "SF"}
                    }
                ],
                "finish_reason": "tool_calls"
            }
        ]);

        let attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("chat")),
            ("gen_ai.provider.name".to_string(), json!("openai")),
            ("gen_ai.request.model".to_string(), json!("gpt-4o")),
            (
                "gen_ai.input.messages".to_string(),
                json!(input_messages.to_string()),
            ),
            (
                "gen_ai.output.messages".to_string(),
                json!(output_messages.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        // input/output preserve the original GenAI shape verbatim (the
        // serialised JSON string is deserialised, nothing else is reshaped).
        assert_eq!(span.input, Some(input_messages));
        assert_eq!(span.output, Some(output_messages));

        // Raw attributes are consumed so they don't leak into the Attributes tab.
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.input.messages")
        );
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.output.messages")
        );
    }

    #[test]
    fn test_parse_gen_ai_semconv_tool_span() {
        // Mirrors pydantic_ai v5 ToolManager output for `execute_tool {name}`.
        let mut attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("execute_tool")),
            ("gen_ai.tool.name".to_string(), json!("get_weather")),
            ("gen_ai.tool.call.id".to_string(), json!("call_abc")),
            (
                "gen_ai.tool.call.arguments".to_string(),
                json!(r#"{"location": "SF"}"#),
            ),
            (
                "gen_ai.tool.call.result".to_string(),
                json!(r#"{"temp_f": 65, "description": "Sunny"}"#),
            ),
        ]);

        // Tool spans arrive with SpanType::Tool inferred from gen_ai.operation.name.
        let attrs_for_type = SpanAttributes::new(attributes.clone());
        assert_eq!(attrs_for_type.span_type(), SpanType::Tool);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "execute_tool get_weather".to_string(),
            attributes: SpanAttributes::new(std::mem::take(&mut attributes)),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Tool,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(json!({"location": "SF"})));
        assert_eq!(
            span.output,
            Some(json!({"temp_f": 65, "description": "Sunny"}))
        );

        // Span name is stripped from `execute_tool {name}` to just the tool name.
        assert_eq!(span.name, "get_weather");

        // `gen_ai.operation.name == "execute_tool"` survives enrichment, so
        // `attributes.span_type()` keeps returning Tool and `is_llm_span()` is false.
        assert!(!span.is_llm_span());
    }

    #[test]
    fn test_gen_ai_invoke_agent_span_renamed_to_agent_name() {
        let mut attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("invoke_agent")),
            ("gen_ai.agent.name".to_string(), json!("triage_agent")),
            (
                "lmnr.span.path".to_string(),
                json!(["root", "invoke_agent triage_agent"]),
            ),
        ]);

        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "invoke_agent triage_agent".to_string(),
            attributes: SpanAttributes::new(std::mem::take(&mut attributes)),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };
        span.parse_and_enrich_attributes();

        assert_eq!(span.name, "triage_agent");
        // Path's last segment is updated in lockstep with the rename.
        assert_eq!(
            span.attributes.raw_attributes.get("lmnr.span.path"),
            Some(&json!(["root", "triage_agent"]))
        );
    }

    #[test]
    fn test_gen_ai_rename_skipped_when_name_attribute_missing_or_empty() {
        // No tool name attribute → name unchanged.
        let mut attributes =
            HashMap::from([("gen_ai.operation.name".to_string(), json!("execute_tool"))]);
        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "execute_tool".to_string(),
            attributes: SpanAttributes::new(std::mem::take(&mut attributes)),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Tool,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };
        span.parse_and_enrich_attributes();
        assert_eq!(span.name, "execute_tool");

        // Empty agent name → name unchanged.
        let mut attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("invoke_agent")),
            ("gen_ai.agent.name".to_string(), json!("")),
        ]);
        let mut span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "invoke_agent".to_string(),
            attributes: SpanAttributes::new(std::mem::take(&mut attributes)),
            start_time: Utc::now(),
            end_time: Utc::now(),
            span_type: SpanType::Default,
            input: None,
            output: None,
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };
        span.parse_and_enrich_attributes();
        assert_eq!(span.name, "invoke_agent");
    }

    #[test]
    fn test_span_type_tool_without_operation_name() {
        // Real-world pydantic_ai tool spans omit gen_ai.operation.name but still carry
        // gen_ai.tool.call.* attributes. Make sure we still recognize them as Tool.
        let attrs = SpanAttributes::new(HashMap::from([
            ("gen_ai.tool.name".to_string(), json!("get_weather")),
            ("gen_ai.tool.call.id".to_string(), json!("call_abc")),
            (
                "gen_ai.tool.call.arguments".to_string(),
                json!(r#"{"location": "SF"}"#),
            ),
            ("gen_ai.tool.call.result".to_string(), json!("Sunny")),
        ]));
        assert_eq!(attrs.span_type(), SpanType::Tool);
    }

    #[test]
    fn test_span_type_from_gen_ai_operation_name() {
        let chat = SpanAttributes::new(HashMap::from([(
            "gen_ai.operation.name".to_string(),
            json!("chat"),
        )]));
        assert_eq!(chat.span_type(), SpanType::LLM);

        let tool = SpanAttributes::new(HashMap::from([(
            "gen_ai.operation.name".to_string(),
            json!("execute_tool"),
        )]));
        assert_eq!(tool.span_type(), SpanType::Tool);

        let agent = SpanAttributes::new(HashMap::from([(
            "gen_ai.operation.name".to_string(),
            json!("invoke_agent"),
        )]));
        // Agent runs stay Default so they render as container spans.
        assert_eq!(agent.span_type(), SpanType::Default);
    }

    #[test]
    fn test_parse_gen_ai_semconv_tool_response_message() {
        // Tool-response messages in pydantic_ai come through gen_ai.input.messages as
        // role=user (or role=tool for some providers) with a single tool_call_response
        // part. The native shape is preserved; the frontend owns rendering.
        let input_messages = json!([
            {
                "role": "user",
                "parts": [
                    {
                        "type": "tool_call_response",
                        "id": "call_abc",
                        "name": "get_weather",
                        "result": {"temp_f": 65}
                    }
                ]
            }
        ]);

        let attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("chat")),
            (
                "gen_ai.input.messages".to_string(),
                json!(input_messages.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(input_messages));
    }

    #[test]
    fn test_gen_ai_system_instructions_prepended_as_system_message() {
        // `gen_ai.system_instructions` is prepended to `gen_ai.input.messages` as a
        // synthetic `{role: "system", parts: [...]}` entry while preserving the
        // native GenAI shape (no ChatMessage conversion).
        let input_messages = json!([{
            "role": "user",
            "parts": [{"type": "text", "content": "Hi"}]
        }]);
        let system_instructions = json!([{"type": "text", "content": "Be helpful"}, {"type": "text", "content": "Answer concisely"}]);

        let attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("chat")),
            (
                "gen_ai.input.messages".to_string(),
                json!(input_messages.to_string()),
            ),
            (
                "gen_ai.system_instructions".to_string(),
                json!(system_instructions.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        let input = span.input.clone().unwrap();
        let arr = input.as_array().expect("input should be an array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["role"], "system");
        assert_eq!(arr[0]["parts"], system_instructions);
        assert_eq!(arr[1], input_messages[0]);
    }

    #[test]
    fn test_gen_ai_system_instructions_as_bare_string_array() {
        // Some emitters ship `gen_ai.system_instructions` as a bare string array
        // (`["Be helpful"]`). The raw payload is preserved as-is inside the
        // synthetic system message's `parts` — we don't reshape it.
        let input_messages = json!([{
            "role": "user",
            "parts": [{"type": "text", "content": "Hi"}]
        }]);
        let system_instructions = json!(["Be helpful", "Answer concisely"]);

        let attributes = HashMap::from([
            ("gen_ai.operation.name".to_string(), json!("chat")),
            (
                "gen_ai.input.messages".to_string(),
                json!(input_messages.to_string()),
            ),
            (
                "gen_ai.system_instructions".to_string(),
                json!(system_instructions.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        let input = span.input.clone().unwrap();
        let arr = input.as_array().expect("input should be an array");
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["role"], "system");
        // Bare strings are preserved verbatim in `parts`.
        assert_eq!(arr[0]["parts"], system_instructions);
    }

    #[test]
    fn test_verbatim_ai_sdk_genai_messages_pass_through() {
        // LAM-1922: the AI SDK v7 integration sends verbatim LanguageModel
        // prompts/responses via `gen_ai.input.messages` / `gen_ai.output.messages`
        // — `{role, content}` messages with dash-typed parts (`tool-call`,
        // `tool-result`, `reasoning`), LanguageModel `file` parts, and
        // `providerOptions` / `providerMetadata`. The app-server must treat them
        // opaquely: deserialize the JSON string, reshape nothing (the frontend
        // owns rendering).
        let input_messages = json!([
            {"role": "system", "content": "You are a helpful assistant."},
            {"role": "user", "content": [
                {"type": "text", "text": "What is in this image?"},
                {"type": "file", "data": "https://example.com/pic.png", "mediaType": "image/png"}
            ]},
            {"role": "assistant", "content": [
                {"type": "reasoning", "text": "Let me look.", "providerOptions": {"anthropic": {"signature": "sig"}}},
                {"type": "tool-call", "toolCallId": "call_1", "toolName": "describe_image", "input": {"detail": "high"}}
            ]},
            {"role": "tool", "content": [
                {"type": "tool-result", "toolCallId": "call_1", "toolName": "describe_image", "output": {"type": "json", "value": {"objects": ["logo"]}}}
            ]}
        ]);
        let output_messages = json!([
            {"role": "assistant", "content": [
                {"type": "text", "text": "The image shows a logo.", "providerMetadata": {"openai": {"itemId": "msg_1"}}}
            ]}
        ]);

        let attributes = HashMap::from([
            (
                "gen_ai.input.messages".to_string(),
                json!(input_messages.to_string()),
            ),
            (
                "gen_ai.output.messages".to_string(),
                json!(output_messages.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        // Byte-for-byte pass-through: only the serialized string is parsed.
        assert_eq!(span.input, Some(input_messages));
        assert_eq!(span.output, Some(output_messages));

        // Consumed so they don't leak into the Attributes tab.
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.input.messages")
        );
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.output.messages")
        );
    }

    /// What openinference-instrumentation-openai recorded for one call with
    /// `OPENINFERENCE_ENABLE_GENAI_SEMCONV=true`, trimmed.
    fn openinference_genai_semconv_attributes() -> HashMap<String, Value> {
        HashMap::from([
            ("openinference.span.kind".to_string(), json!("LLM")),
            ("gen_ai.operation.name".to_string(), json!("chat")),
            ("llm.model_name".to_string(), json!("gpt-4.1-mini")),
            ("llm.token_count.prompt".to_string(), json!(12)),
            (
                "llm.input_messages.0.message.role".to_string(),
                json!("user"),
            ),
            (
                "llm.input_messages.0.message.content".to_string(),
                json!("Weather in Paris?"),
            ),
            (
                "llm.output_messages.0.message.role".to_string(),
                json!("assistant"),
            ),
            (
                "llm.output_messages.0.message.tool_calls.0.tool_call.function.name".to_string(),
                json!("get_weather"),
            ),
            (
                "gen_ai.input.messages".to_string(),
                json!(
                    json!([{"role": "user", "parts": [{"type": "text", "content": "Weather in Paris?"}]}])
                        .to_string()
                ),
            ),
            (
                "gen_ai.output.messages".to_string(),
                json!(
                    json!([{"role": "assistant", "parts": [{"type": "tool_call", "id": "call_1", "name": "get_weather", "arguments": {"city": "Paris"}}]}])
                        .to_string()
                ),
            ),
        ])
    }

    fn llm_message_keys(span: &Span) -> Vec<&str> {
        let mut keys: Vec<&str> = span
            .attributes
            .raw_attributes
            .keys()
            .map(String::as_str)
            .filter(|key| {
                key.starts_with("llm.input_messages.") || key.starts_with("llm.output_messages.")
            })
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn test_openinference_genai_semconv_drops_flattened_message_copies() {
        let mut span = make_llm_span(openinference_genai_semconv_attributes());
        span.parse_and_enrich_attributes();

        assert_eq!(
            span.input,
            Some(
                json!([{"role": "user", "parts": [{"type": "text", "content": "Weather in Paris?"}]}])
            )
        );
        assert!(span.output.is_some());
        assert!(llm_message_keys(&span).is_empty());
        // Only the message copies go; the rest of openinference's `llm.*` stays.
        assert!(
            span.attributes
                .raw_attributes
                .contains_key("llm.model_name")
        );
        assert!(
            span.attributes
                .raw_attributes
                .contains_key("llm.token_count.prompt")
        );
    }

    #[test]
    fn test_openinference_keeps_flattened_messages_without_their_genai_copy() {
        let mut attributes = openinference_genai_semconv_attributes();
        attributes.remove("gen_ai.output.messages");
        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(
            llm_message_keys(&span),
            vec![
                "llm.output_messages.0.message.role",
                "llm.output_messages.0.message.tool_calls.0.tool_call.function.name",
            ]
        );
    }

    #[test]
    fn test_flattened_messages_kept_without_openinference_span_kind() {
        let mut attributes = openinference_genai_semconv_attributes();
        attributes.remove("openinference.span.kind");
        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(llm_message_keys(&span).len(), 4);
    }

    #[test]
    fn test_verbatim_genai_messages_take_precedence_over_ai_prompt_messages() {
        // Transition safety (LAM-1922 rollout): if a span carries BOTH the legacy
        // `ai.prompt.messages` reshape and verbatim `gen_ai.input.messages` /
        // `gen_ai.output.messages`, the verbatim GenAI attributes win — the
        // GenAI block runs after the legacy handlers and overwrites input/output.
        let verbatim_input = json!([
            {"role": "user", "content": [
                {"type": "tool-call", "toolCallId": "c1", "toolName": "t", "input": {}}
            ]}
        ]);
        let verbatim_output = json!([
            {"role": "assistant", "content": [{"type": "text", "text": "verbatim answer"}]}
        ]);

        let attributes = HashMap::from([
            (
                "ai.prompt.messages".to_string(),
                json!(r#"[{"role":"user","content":[{"type":"text","text":"legacy prompt"}]}]"#),
            ),
            ("ai.response.text".to_string(), json!("legacy answer")),
            (
                "gen_ai.input.messages".to_string(),
                json!(verbatim_input.to_string()),
            ),
            (
                "gen_ai.output.messages".to_string(),
                json!(verbatim_output.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(verbatim_input));
        assert_eq!(span.output, Some(verbatim_output));
    }

    #[test]
    fn test_normalize_aisdk_does_not_touch_verbatim_genai_messages() {
        // `normalize_aisdk_attributes` copies `{prefix}.prompt.messages` →
        // `ai.prompt.messages` (and token attrs) but must never synthesize or
        // rewrite `gen_ai.input.messages` / `gen_ai.output.messages`. When a span
        // carries both the operation-prefixed legacy attrs and the verbatim GenAI
        // attrs, the verbatim input/output still win end-to-end.
        let verbatim_input = json!([
            {"role": "user", "content": [{"type": "text", "text": "verbatim"}]}
        ]);

        let attributes = HashMap::from([
            ("aisdk.model.id".to_string(), json!("gpt-4o")),
            ("generateText.usage.inputTokens".to_string(), json!(50)),
            ("generateText.usage.outputTokens".to_string(), json!(100)),
            (
                "generateText.prompt.messages".to_string(),
                json!(r#"[{"role":"user","content":[{"type":"text","text":"legacy"}]}]"#),
            ),
            (
                "gen_ai.input.messages".to_string(),
                json!(verbatim_input.to_string()),
            ),
        ]);

        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        // Token/model normalization still applies…
        assert_eq!(span.attributes.input_tokens().total(), 50);
        assert_eq!(span.attributes.output_tokens(), 100);
        // …but the verbatim GenAI input overwrites the legacy reshape.
        assert_eq!(span.input, Some(verbatim_input));
        // Normalization never fabricates verbatim GenAI attributes.
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.output.messages")
        );
    }

    #[test]
    fn lmnr_span_input_output_are_removed_from_raw_attributes() {
        // LAM-2116: the values are copied into `span.input` / `span.output`, so
        // leaving them in `raw_attributes` duplicated the whole payload over the
        // queue. `should_keep_attribute` dropped them at the consumer anyway.
        let attributes = HashMap::from([
            (INPUT_ATTRIBUTE_NAME.to_string(), json!(r#"{"goal":"fly"}"#)),
            (OUTPUT_ATTRIBUTE_NAME.to_string(), json!(r#"{"done":true}"#)),
        ]);

        let mut span = Span {
            span_type: SpanType::Default,
            ..make_llm_span(attributes)
        };
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(json!({"goal": "fly"})));
        assert_eq!(span.output, Some(json!({"done": true})));
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(INPUT_ATTRIBUTE_NAME)
        );
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(OUTPUT_ATTRIBUTE_NAME)
        );
    }

    #[test]
    fn lmnr_span_input_keeps_parts_it_cannot_parse() {
        // The opencode plugin's history: a reasoning part has no variant, and a
        // tool call without `toolName` does not parse as one.
        let input = json!([{
            "role": "assistant",
            "content": [
                {"type": "reasoning", "text": ""},
                {"type": "text", "text": "Searching."},
                {"type": "tool-call", "toolCallId": "c1", "toolName": "grep", "input": {"pattern": "a"}},
                {"type": "tool-call", "id": "c2", "name": "grep", "input": {"pattern": "b"}}
            ]
        }]);
        let attributes =
            HashMap::from([(INPUT_ATTRIBUTE_NAME.to_string(), json!(input.to_string()))]);
        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(
            span.input,
            Some(json!([{
                "role": "assistant",
                "content": [
                    {"type": "reasoning", "text": ""},
                    {"type": "text", "text": "Searching."},
                    {"type": "tool_call", "name": "grep", "id": "c1", "arguments": {"pattern": "a"}},
                    {"type": "tool-call", "id": "c2", "name": "grep", "input": {"pattern": "b"}}
                ]
            }]))
        );
    }

    #[test]
    fn content_that_is_not_a_part_list_stays_text() {
        let input = json!([
            {"role": "user", "content": [1, 2]},
            {"role": "user", "content": [{"type": "text", "text": "a"}, "b"]}
        ]);
        let attributes =
            HashMap::from([(INPUT_ATTRIBUTE_NAME.to_string(), json!(input.to_string()))]);
        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(
            span.input,
            Some(json!([
                {"role": "user", "content": "[1,2]"},
                {"role": "user", "content": r#"[{"type":"text","text":"a"},"b"]"#}
            ]))
        );
    }

    #[test]
    fn genai_prompt_content_keeps_parts_it_cannot_parse() {
        let attributes = HashMap::from([
            ("gen_ai.prompt.0.role".to_string(), json!("assistant")),
            (
                "gen_ai.prompt.0.content".to_string(),
                json!(r#"[{"type":"thinking","thinking":"hm"},{"type":"text","text":"ok"}]"#),
            ),
            ("gen_ai.prompt.1.role".to_string(), json!("user")),
            ("gen_ai.prompt.1.content".to_string(), json!("[1, 2, 3]")),
        ]);
        let mut span = make_llm_span(attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(
            span.input,
            Some(json!([
                {
                    "role": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": "hm"},
                        {"type": "text", "text": "ok"}
                    ]
                },
                {"role": "user", "content": "[1, 2, 3]"}
            ]))
        );
    }

    #[test]
    fn metadata_only_span_skips_clickhouse_and_metadata_extraction_works() {
        let attributes = HashMap::from([
            (
                super::super::span_attributes::SPAN_METADATA_ONLY.to_string(),
                json!(true),
            ),
            (
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata.score"),
                json!(0.85),
            ),
            (
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata.reviewer"),
                json!("alice"),
            ),
        ]);

        let span = Span {
            span_id: Uuid::new_v4(),
            project_id: Uuid::new_v4(),
            trace_id: Uuid::new_v4(),
            parent_span_id: None,
            name: "lmnr.trace.metadata".to_string(),
            attributes: SpanAttributes::new(attributes),
            input: None,
            output: None,
            span_type: SpanType::Default,
            start_time: Utc::now(),
            end_time: Utc::now(),
            events: vec![],
            status: None,
            tags: None,
            size_bytes: 0,
        };

        assert!(span.attributes.is_metadata_only());
        assert!(!span.should_record_to_clickhouse());
        let metadata = span.attributes.metadata().expect("metadata expected");
        assert_eq!(metadata.get("score"), Some(&json!(0.85)));
        assert_eq!(metadata.get("reviewer"), Some(&json!("alice")));
    }

    fn to_any_value(value: any_value::Value) -> AnyValue {
        AnyValue { value: Some(value) }
    }

    fn string_any_value(s: &str) -> AnyValue {
        to_any_value(any_value::Value::StringValue(s.to_string()))
    }

    fn kvlist_any_value(entries: Vec<(&str, AnyValue)>) -> AnyValue {
        to_any_value(any_value::Value::KvlistValue(KeyValueList {
            values: entries
                .into_iter()
                .map(|(key, value)| KeyValue {
                    key: key.to_string(),
                    value: Some(value),
                })
                .collect(),
        }))
    }

    #[test]
    fn structured_otel_attributes_feed_input_output_and_metadata() {
        let otel = OtelSpan {
            trace_id: vec![1u8; 16],
            span_id: vec![2u8; 8],
            name: "plan_trip".to_string(),
            attributes: vec![
                KeyValue {
                    key: INPUT_ATTRIBUTE_NAME.to_string(),
                    value: Some(kvlist_any_value(vec![
                        ("goal", string_any_value("fly")),
                        (
                            "stops",
                            to_any_value(any_value::Value::ArrayValue(ArrayValue {
                                values: vec![
                                    to_any_value(any_value::Value::IntValue(1)),
                                    to_any_value(any_value::Value::IntValue(2)),
                                ],
                            })),
                        ),
                    ])),
                },
                KeyValue {
                    key: OUTPUT_ATTRIBUTE_NAME.to_string(),
                    value: Some(kvlist_any_value(vec![(
                        "done",
                        to_any_value(any_value::Value::BoolValue(true)),
                    )])),
                },
                KeyValue {
                    key: format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata"),
                    value: Some(kvlist_any_value(vec![("team", string_any_value("core"))])),
                },
            ],
            ..Default::default()
        };

        let mut span = Span::from_otel_span(otel, Uuid::new_v4());
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(json!({"goal": "fly", "stops": [1, 2]})));
        assert_eq!(span.output, Some(json!({"done": true})));
        let metadata = span.attributes.metadata().expect("metadata expected");
        assert_eq!(metadata.get("team"), Some(&json!("core")));
    }

    #[test]
    fn empty_lmnr_span_input_does_not_set_input() {
        let attributes = HashMap::from([(INPUT_ATTRIBUTE_NAME.to_string(), Value::Null)]);
        let mut span = Span {
            span_type: SpanType::Default,
            ..make_llm_span(attributes)
        };
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, None);
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key(INPUT_ATTRIBUTE_NAME)
        );
    }

    #[test]
    fn structured_metadata_merges_with_flattened_keys() {
        let attributes = HashMap::from([
            (
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata"),
                json!({"env": "prod", "score": 1}),
            ),
            (
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata.score"),
                json!(2),
            ),
            ("ai.telemetry.metadata".to_string(), json!({"run": "r1"})),
        ]);

        let metadata = SpanAttributes::new(attributes)
            .metadata()
            .expect("metadata expected");

        assert_eq!(metadata.get("env"), Some(&json!("prod")));
        assert_eq!(metadata.get("score"), Some(&json!(2)));
        assert_eq!(metadata.get("run"), Some(&json!("r1")));
    }

    #[test]
    fn test_newer_semconv_usage_spellings_normalize_to_legacy_keys() {
        let attributes = HashMap::from([
            ("gen_ai.usage.input_tokens".to_string(), json!(100)),
            ("gen_ai.usage.output_tokens".to_string(), json!(50)),
            (
                "gen_ai.usage.cache_write.input_tokens".to_string(),
                json!(25),
            ),
            (
                "gen_ai.usage.reasoning.output_tokens".to_string(),
                json!(20),
            ),
            ("gen_ai.usage.audio.input_tokens".to_string(), json!(10)),
            ("gen_ai.usage.audio.output_tokens".to_string(), json!(5)),
        ]);

        let mut attrs = SpanAttributes::new(attributes);
        attrs.normalize_aisdk_attributes();

        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_CACHE_WRITE_INPUT_TOKENS),
            Some(&json!(25))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_USAGE_REASONING_TOKENS),
            Some(&json!(20))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_USAGE_AUDIO_INPUT_TOKENS),
            Some(&json!(10))
        );
        assert_eq!(
            attrs.raw_attributes.get(GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS),
            Some(&json!(5))
        );
        let input_tokens = attrs.input_tokens();
        assert_eq!(input_tokens.cache_write_tokens, 25);
        assert_eq!(input_tokens.regular_input_tokens, 75);
    }

    fn make_default_span(name: &str, attributes: HashMap<String, Value>) -> Span {
        let attributes = SpanAttributes::new(attributes);
        Span {
            name: name.to_string(),
            span_type: attributes.span_type(),
            attributes,
            ..make_llm_span(HashMap::new())
        }
    }

    fn ai_sdk_wrapper_content_attributes() -> HashMap<String, Value> {
        HashMap::from([
            (
                "ai.prompt".to_string(),
                json!(
                    json!({"system": "sys", "messages": [{"role": "user", "content": "hi"}]})
                        .to_string()
                ),
            ),
            ("ai.response.text".to_string(), json!("hello")),
            ("ai.response.reasoning".to_string(), json!("thinking")),
            ("ai.response.toolCalls".to_string(), json!("[]")),
            ("ai.response.finishReason".to_string(), json!("stop")),
        ])
    }

    #[test]
    fn test_ai_sdk_wrapper_span_drops_content_and_keeps_function_id_rename() {
        // `ai.prompt` as AI SDK v5/v6 send it, the `"_"` placeholder the Laminar SDK
        // leaves after stripping, and no `ai.prompt` at all (stripped by the exporter).
        let prompts = [
            ai_sdk_wrapper_content_attributes().remove("ai.prompt"),
            Some(json!("_")),
            None,
        ];
        for prompt in prompts {
            let mut attributes = ai_sdk_wrapper_content_attributes();
            attributes.remove("ai.prompt");
            if let Some(prompt) = prompt {
                attributes.insert("ai.prompt".to_string(), prompt);
            }
            attributes.extend([
                ("ai.operationId".to_string(), json!("ai.streamText")),
                (
                    "operation.name".to_string(),
                    json!("ai.streamText session.llm"),
                ),
                ("ai.telemetry.functionId".to_string(), json!("session.llm")),
                ("ai.usage.inputTokens".to_string(), json!(10)),
                (
                    "lmnr.span.path".to_string(),
                    json!(["turn", "ai.streamText"]),
                ),
            ]);
            let mut span = make_default_span("ai.streamText", attributes);
            span.parse_and_enrich_attributes();

            assert_eq!(span.span_type, SpanType::Default);
            assert!(span.input.is_none());
            assert!(span.output.is_none());
            for key in AISDK_WRAPPER_CONTENT_ATTRIBUTES {
                assert!(!span.attributes.raw_attributes.contains_key(*key));
            }
            assert_eq!(
                span.attributes
                    .raw_attributes
                    .get("ai.response.finishReason"),
                Some(&json!("stop"))
            );
            assert_eq!(span.name, "session.llm");
            assert_eq!(
                span.attributes.raw_attributes.get("lmnr.span.path"),
                Some(&json!(["turn", "session.llm"]))
            );
        }
    }

    #[test]
    fn test_ai_sdk_do_stream_llm_span_is_not_treated_as_wrapper() {
        let mut attributes = ai_sdk_wrapper_content_attributes();
        attributes.remove("ai.prompt");
        attributes.extend([
            (
                "ai.operationId".to_string(),
                json!("ai.streamText.doStream"),
            ),
            (
                "operation.name".to_string(),
                json!("ai.streamText.doStream session.llm"),
            ),
            ("gen_ai.system".to_string(), json!("anthropic")),
            (
                "ai.prompt.messages".to_string(),
                json!(json!([{"role": "user", "content": "hi"}]).to_string()),
            ),
        ]);
        let mut span = make_default_span("ai.streamText.doStream", attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(span.span_type, SpanType::LLM);
        assert_eq!(span.name, "ai.streamText.doStream");
        let input: Vec<ChatMessage> = serde_json::from_value(span.input.unwrap()).unwrap();
        assert_eq!(input.len(), 1);
        assert_eq!(input[0].role, "user");
        let output: Vec<ChatMessage> = serde_json::from_value(span.output.unwrap()).unwrap();
        assert_eq!(output[0].role, "assistant");
    }

    #[test]
    fn test_ai_sdk_prompt_on_llm_span_is_still_parsed() {
        let mut attributes = ai_sdk_wrapper_content_attributes();
        attributes.insert("ai.operationId".to_string(), json!("ai.generateText"));
        attributes.insert("gen_ai.system".to_string(), json!("openai"));
        let mut span = make_default_span("ai.generateText", attributes);
        span.parse_and_enrich_attributes();

        assert_eq!(span.span_type, SpanType::LLM);
        let input: Vec<ChatMessage> = serde_json::from_value(span.input.unwrap()).unwrap();
        assert_eq!(input.len(), 2);
        assert_eq!(input[0].role, "system");
        assert!(span.output.is_some());
    }

    #[test]
    fn test_gen_ai_retrieval_span_content() {
        let mut span = make_default_span(
            "retrieval docs_store",
            HashMap::from([
                ("gen_ai.operation.name".to_string(), json!("retrieval")),
                (
                    "gen_ai.retrieval.query.text".to_string(),
                    json!("capital of France"),
                ),
                (
                    "gen_ai.retrieval.documents".to_string(),
                    json!(r#"[{"id": "doc_1", "score": 0.9}]"#),
                ),
            ]),
        );
        assert_eq!(span.span_type, SpanType::Default);
        span.parse_and_enrich_attributes();

        assert_eq!(span.input, Some(json!("capital of France")));
        assert_eq!(span.output, Some(json!([{"id": "doc_1", "score": 0.9}])));
        assert!(
            !span
                .attributes
                .raw_attributes
                .contains_key("gen_ai.retrieval.documents")
        );
    }

    #[test]
    fn test_gen_ai_memory_span_content() {
        let records = json!([{"id": "m1", "content": "prefers aisle seats"}]);

        let mut search = make_default_span(
            "search_memory",
            HashMap::from([
                ("gen_ai.operation.name".to_string(), json!("search_memory")),
                ("gen_ai.memory.query.text".to_string(), json!("seat")),
                ("gen_ai.memory.records".to_string(), records.clone()),
            ]),
        );
        search.parse_and_enrich_attributes();
        assert_eq!(search.span_type, SpanType::Default);
        assert_eq!(search.input, Some(json!("seat")));
        assert_eq!(search.output, Some(records.clone()));

        let mut create = make_default_span(
            "create_memory",
            HashMap::from([
                ("gen_ai.operation.name".to_string(), json!("create_memory")),
                ("gen_ai.memory.records".to_string(), records.clone()),
            ]),
        );
        create.parse_and_enrich_attributes();
        assert_eq!(create.input, Some(records));
        assert_eq!(create.output, None);
    }

    // Payloads copied verbatim from a real Broadcast trace of a tool-calling turn.
    const OPENROUTER_PROMPT: &str = r#"{"messages":[{"role":"user","content":"What's the weather in Paris?"},{"role":"assistant","content":null,"refusal":null,"tool_calls":[{"type":"function","index":0,"id":"call_3Fd7i9rG","function":{"name":"get_weather","arguments":"{\"city\":\"Paris\"}"}}]},{"role":"tool","tool_call_id":"call_3Fd7i9rG","content":"14°C, light rain."}]}"#;
    const OPENROUTER_COMPLETION: &str = r#"{"completion":"It is 14°C with light rain in Paris.","reasoning":null,"toolCalls":[],"rawRequest":{"model":"openai/gpt-4o-mini","_skin":"chat-completions"}}"#;

    /// Attributes of an OpenRouter Broadcast generation span, trimmed to the keys
    /// we read. `session.id` only appears when the caller sets `session_id`.
    fn openrouter_generation_attributes() -> HashMap<String, Value> {
        HashMap::from([
            (
                "trace.metadata.openrouter.source".to_string(),
                json!("openrouter"),
            ),
            (GEN_AI_SYSTEM.to_string(), json!("openrouter")),
            (GEN_AI_OPERATION_NAME.to_string(), json!("chat")),
            (OPENROUTER_SPAN_TYPE.to_string(), json!("generation")),
            (
                GEN_AI_REQUEST_MODEL.to_string(),
                json!("openai/gpt-4o-mini"),
            ),
            (GEN_AI_PROMPT.to_string(), json!(OPENROUTER_PROMPT)),
            (OPENROUTER_SPAN_INPUT.to_string(), json!(OPENROUTER_PROMPT)),
            (GEN_AI_COMPLETION.to_string(), json!(OPENROUTER_COMPLETION)),
            (
                OPENROUTER_SPAN_OUTPUT.to_string(),
                json!(OPENROUTER_COMPLETION),
            ),
            (SESSION_ID.to_string(), json!("session-1")),
            (USER_ID.to_string(), json!("org_33pG5Ufhx")),
            (TRACE_NAME.to_string(), json!("OpenRouter Request")),
            (GEN_AI_INPUT_TOKENS.to_string(), json!(16)),
            (GEN_AI_OUTPUT_TOKENS.to_string(), json!(24)),
        ])
    }

    fn otel_span(name: &str, attributes: HashMap<String, Value>) -> OtelSpan {
        OtelSpan {
            trace_id: vec![1u8; 16],
            span_id: vec![2u8; 8],
            name: name.to_string(),
            attributes: attributes
                .into_iter()
                .map(|(key, value)| KeyValue {
                    key,
                    value: Some(AnyValue {
                        value: Some(match value {
                            Value::Number(n) => match n.as_i64() {
                                Some(int) => any_value::Value::IntValue(int),
                                None => any_value::Value::DoubleValue(n.as_f64().unwrap_or(0.0)),
                            },
                            other => any_value::Value::StringValue(json_value_to_string(&other)),
                        }),
                    }),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn test_parse_and_enrich_attributes_openrouter_broadcast() {
        let mut span = Span::from_otel_span(
            otel_span("LLM Generation", openrouter_generation_attributes()),
            Uuid::new_v4(),
        );
        assert_eq!(span.span_type, SpanType::LLM);

        span.parse_and_enrich_attributes();

        // Input passes through verbatim, tool calls included.
        let expected_input =
            serde_json::from_str::<Value>(OPENROUTER_PROMPT).unwrap()["messages"].clone();
        assert_eq!(span.input.unwrap(), expected_input);
        // Output is emitted in the GenAI `parts` shape so reasoning can render as thinking.
        assert_eq!(
            span.output.unwrap(),
            json!([{
                "role": "assistant",
                "parts": [{"type": "text", "content": "It is 14°C with light rain in Paris."}]
            }])
        );
        // Neither copy of the payload is duplicated into the attributes blob.
        for key in [
            GEN_AI_PROMPT,
            GEN_AI_COMPLETION,
            OPENROUTER_SPAN_INPUT,
            OPENROUTER_SPAN_OUTPUT,
        ] {
            assert!(!span.attributes.raw_attributes.contains_key(key));
        }

        assert_eq!(span.attributes.session_id(), Some("session-1".to_string()));
        assert_eq!(span.attributes.user_id(), Some("org_33pG5Ufhx".to_string()));
        assert_eq!(
            span.attributes.trace_name(),
            Some("OpenRouter Request".to_string())
        );
    }

    #[test]
    fn test_openrouter_usage_and_cost_attributes() {
        // Real numbers from Broadcast's "send test trace", where `input_tokens` (50)
        // is the total and `input_tokens.cached` (20) a subset of it.
        let mut attributes = openrouter_generation_attributes();
        attributes.extend([
            (GEN_AI_INPUT_TOKENS.to_string(), json!(50)),
            (GEN_AI_OUTPUT_TOKENS.to_string(), json!(100)),
            (GEN_AI_USAGE_INPUT_TOKENS_CACHED.to_string(), json!(20)),
            (GEN_AI_USAGE_OUTPUT_TOKENS_REASONING.to_string(), json!(10)),
            (GEN_AI_INPUT_COST.to_string(), json!(0.005)),
            (GEN_AI_OUTPUT_COST.to_string(), json!(0.015)),
            (GEN_AI_USAGE_TOTAL_COST.to_string(), json!(0.02)),
        ]);

        let mut span =
            Span::from_otel_span(otel_span("Test Generation", attributes), Uuid::new_v4());
        span.parse_and_enrich_attributes();
        let attributes = &mut span.attributes;

        let input_tokens = attributes.input_tokens();
        assert_eq!(input_tokens.total(), 50);
        assert_eq!(input_tokens.cache_read_tokens, 20);
        // Cached tokens are subtracted from the total rather than added to it.
        assert_eq!(input_tokens.regular_input_tokens, 30);
        assert_eq!(attributes.output_tokens(), 100);
        assert_eq!(attributes.int_attr(GEN_AI_USAGE_REASONING_TOKENS), Some(10));

        assert_eq!(attributes.input_cost(), Some(0.005));
        assert_eq!(attributes.output_cost(), Some(0.015));
        // The emitter's own total, not our input + output sum.
        assert_eq!(attributes.total_cost(), Some(0.02));
    }

    #[test]
    fn test_set_usage_records_usd_for_costs_laminar_calculates() {
        let mut attributes = SpanAttributes::new(HashMap::new());
        attributes.set_usage(&SpanUsage {
            input_cost: 0.001,
            output_cost: 0.002,
            total_cost: 0.003,
            ..Default::default()
        });

        let raw = &attributes.raw_attributes;
        assert_eq!(raw.get(GEN_AI_USAGE_COST_CURRENCY), Some(&json!("USD")));
        // The change is additive: the cost values are written as before.
        assert_eq!(raw.get(GEN_AI_TOTAL_COST), Some(&json!(0.003)));
        assert_eq!(raw.get(GEN_AI_INPUT_COST), Some(&json!(0.001)));
        assert_eq!(raw.get(GEN_AI_OUTPUT_COST), Some(&json!(0.002)));
    }

    #[test]
    fn test_set_usage_keeps_the_currency_the_emitter_reported() {
        let mut attributes = SpanAttributes::new(HashMap::new());
        attributes.set_usage(&SpanUsage {
            total_cost: 0.5,
            cost_currency: Some("EUR".to_string()),
            ..Default::default()
        });

        assert_eq!(
            attributes.raw_attributes.get(GEN_AI_USAGE_COST_CURRENCY),
            Some(&json!("EUR"))
        );
    }

    #[test]
    fn test_cost_currency_reads_iso_4217_codes_only() {
        let currency_of = |value: Value| {
            SpanAttributes::new(HashMap::from([(
                GEN_AI_USAGE_COST_CURRENCY.to_string(),
                value,
            )]))
            .cost_currency()
        };

        assert_eq!(currency_of(json!("EUR")), Some("EUR".to_string()));
        // Case and surrounding spaces are normalized.
        assert_eq!(currency_of(json!(" inr ")), Some("INR".to_string()));
        // Anything that is not a three-letter code is ignored, so the default applies.
        assert_eq!(currency_of(json!("euros")), None);
        assert_eq!(currency_of(json!("")), None);
        assert_eq!(currency_of(json!("$")), None);
        assert_eq!(currency_of(json!(978)), None);
    }

    #[test]
    fn test_openrouter_provider_attempt_span_is_not_llm() {
        // The child's real attributes: `gen_ai.operation.name = "chat"` with no model
        // and no usage, so `span.type` is the only thing keeping it out of LLM.
        let child = HashMap::from([
            (GEN_AI_OPERATION_NAME.to_string(), json!("chat")),
            (OPENROUTER_SPAN_TYPE.to_string(), json!("span")),
            ("span.metadata.attempt_index".to_string(), json!(0)),
            (
                "trace.metadata.openrouter.provider_name".to_string(),
                json!("OpenAI"),
            ),
        ]);
        let span = Span::from_otel_span(
            otel_span("provider attempt 1: OpenAI", child.clone()),
            Uuid::new_v4(),
        );
        assert_eq!(span.span_type, SpanType::Default);
        assert!(!span.is_llm_span());

        // Without the vendor marker the same `span.type` must not demote anything.
        let mut unmarked = child;
        unmarked.remove("trace.metadata.openrouter.provider_name");
        let span = Span::from_otel_span(otel_span("chat", unmarked), Uuid::new_v4());
        assert_eq!(span.span_type, SpanType::LLM);
    }

    #[test]
    fn test_provider_name_falls_back_to_gen_ai_provider_name() {
        let provider = |attrs: Vec<(&str, Value)>| {
            SpanAttributes::new(attrs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
                .provider_name()
        };

        // anthropic >= 1.14's native spans set only `gen_ai.provider.name`.
        assert_eq!(
            provider(vec![(GEN_AI_PROVIDER_NAME, json!("anthropic"))]),
            Some("anthropic".to_string())
        );
        // Well-known dotted values map to the `model_costs` provider prefixes.
        assert_eq!(
            provider(vec![(GEN_AI_PROVIDER_NAME, json!("aws.bedrock"))]),
            Some("bedrock".to_string())
        );
        assert_eq!(
            provider(vec![(GEN_AI_PROVIDER_NAME, json!("gcp.vertex_ai"))]),
            Some("vertex_ai".to_string())
        );
        assert_eq!(
            provider(vec![(GEN_AI_PROVIDER_NAME, json!("azure.ai.openai"))]),
            Some("azure".to_string())
        );
        // `gen_ai.system` still wins when both are set.
        assert_eq!(
            provider(vec![
                (GEN_AI_SYSTEM, json!("Anthropic")),
                (GEN_AI_PROVIDER_NAME, json!("aws.bedrock")),
            ]),
            Some("anthropic".to_string())
        );
        // Dotted `gen_ai.system` values keep only the first segment.
        assert_eq!(
            provider(vec![(GEN_AI_SYSTEM, json!("openai.chat"))]),
            Some("openai".to_string())
        );
        assert_eq!(provider(vec![]), None);
    }
}

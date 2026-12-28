//! Attribute names converters write and the request parameter mapping, as
//! the Python SDK's bridges write them (`bridges/shared/attributes.py`).

use serde_json::{Map, Value};

pub const SPAN_TYPE: &str = "lmnr.span.type";
pub const SPAN_INPUT: &str = "lmnr.span.input";
pub const SPAN_OUTPUT: &str = "lmnr.span.output";
pub const SPAN_BRIDGE_NAME: &str = "lmnr.span.bridge.name";
pub const ASSOCIATION_SESSION_ID: &str = "lmnr.association.properties.session_id";
pub const ASSOCIATION_USER_ID: &str = "lmnr.association.properties.user_id";
pub const ASSOCIATION_TAGS: &str = "lmnr.association.properties.tags";

pub const GEN_AI_INPUT_MESSAGES: &str = "gen_ai.input.messages";
pub const GEN_AI_OUTPUT_MESSAGES: &str = "gen_ai.output.messages";
pub const GEN_AI_TOOL_DEFINITIONS: &str = "gen_ai.tool.definitions";
pub const GEN_AI_SYSTEM: &str = "gen_ai.system";
pub const GEN_AI_REQUEST_MODEL: &str = "gen_ai.request.model";
pub const GEN_AI_RESPONSE_MODEL: &str = "gen_ai.response.model";
pub const GEN_AI_RESPONSE_ID: &str = "gen_ai.response.id";
pub const GEN_AI_RESPONSE_FINISH_REASONS: &str = "gen_ai.response.finish_reasons";
pub const GEN_AI_REQUEST_TEMPERATURE: &str = "gen_ai.request.temperature";
pub const GEN_AI_REQUEST_MAX_TOKENS: &str = "gen_ai.request.max_tokens";
pub const GEN_AI_REQUEST_STOP_SEQUENCES: &str = "gen_ai.request.stop_sequences";
pub const GEN_AI_REQUEST_REASONING_LEVEL: &str = "gen_ai.request.reasoning.level";
pub const GEN_AI_REQUEST_THINKING_TYPE: &str = "gen_ai.request.thinking_type";
pub const GEN_AI_REQUEST_THINKING_BUDGET: &str = "gen_ai.request.thinking_budget";
pub const GEN_AI_REQUEST_THINKING_LEVEL: &str = "gen_ai.request.thinking_level";
pub const GEN_AI_REQUEST_EFFORT: &str = "gen_ai.request.effort";

pub const GEN_AI_USAGE_INPUT_TOKENS: &str = "gen_ai.usage.input_tokens";
pub const GEN_AI_USAGE_OUTPUT_TOKENS: &str = "gen_ai.usage.output_tokens";
pub const LLM_USAGE_TOTAL_TOKENS: &str = "llm.usage.total_tokens";
pub const GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS: &str = "gen_ai.usage.cache_read.input_tokens";
pub const GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS: &str = "gen_ai.usage.cache_write.input_tokens";
pub const GEN_AI_USAGE_REASONING_OUTPUT_TOKENS: &str = "gen_ai.usage.reasoning.output_tokens";
pub const GEN_AI_USAGE_INPUT_COST: &str = "gen_ai.usage.input_cost";
pub const GEN_AI_USAGE_OUTPUT_COST: &str = "gen_ai.usage.output_cost";
pub const GEN_AI_USAGE_COST: &str = "gen_ai.usage.cost";

/// Model parameter keys -> the request attributes Laminar's instrumentations
/// write. The first key present wins (the max-token aliases).
const NUMBER_MODEL_PARAMETERS: [(&str, &str); 10] = [
    ("temperature", GEN_AI_REQUEST_TEMPERATURE),
    ("top_p", "gen_ai.request.top_p"),
    ("top_k", "gen_ai.request.top_k"),
    ("max_tokens", GEN_AI_REQUEST_MAX_TOKENS),
    ("max_completion_tokens", GEN_AI_REQUEST_MAX_TOKENS),
    ("max_output_tokens", GEN_AI_REQUEST_MAX_TOKENS),
    ("frequency_penalty", "gen_ai.request.frequency_penalty"),
    ("presence_penalty", "gen_ai.request.presence_penalty"),
    ("seed", "gen_ai.request.seed"),
    ("n", "gen_ai.request.choice.count"),
];
const STRING_MODEL_PARAMETERS: [(&str, &str); 3] = [
    ("reasoning_effort", GEN_AI_REQUEST_REASONING_LEVEL),
    ("reasoning_summary", "gen_ai.request.reasoning_summary"),
    ("service_tier", "gen_ai.request.service_tier"),
];

/// Request attributes from a model parameters object, and the parameters
/// left unmapped. Non-numeric values are skipped (Python LangChain records an
/// unset `max_tokens` as "Infinity").
pub fn model_parameter_attributes(
    params: &Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>) {
    let mut out = Map::new();
    let mut rest = params.clone();
    for (key, attribute) in NUMBER_MODEL_PARAMETERS {
        if let Some(value) = params.get(key).filter(|value| value.is_number())
            && !out.contains_key(attribute)
        {
            out.insert(attribute.to_string(), value.clone());
            rest.remove(key);
        }
    }
    for (key, attribute) in STRING_MODEL_PARAMETERS {
        if let Some(value) = params.get(key).and_then(Value::as_str)
            && !value.is_empty()
        {
            out.insert(attribute.to_string(), Value::String(value.to_string()));
            rest.remove(key);
        }
    }
    let stops = match params.get("stop") {
        Some(Value::String(stop)) => Some(vec![Value::String(stop.clone())]),
        Some(Value::Array(stops)) if !stops.is_empty() && stops.iter().all(Value::is_string) => {
            Some(stops.clone())
        }
        _ => None,
    };
    if let Some(stops) = stops {
        out.insert(
            GEN_AI_REQUEST_STOP_SEQUENCES.to_string(),
            Value::Array(stops),
        );
        rest.remove("stop");
    }
    (out, rest)
}

/// A LangChain-style provider name (`ls_provider`) as Laminar's model prices
/// name the provider.
pub fn provider_name(provider: &str) -> &str {
    match provider {
        "amazon_bedrock" => "bedrock",
        "google_vertexai" => "vertex_ai",
        "google_genai" => "gemini",
        other => other,
    }
}

/// A value as the JSON text the SDKs send for structured attributes
/// (`lmnr.span.input`, `gen_ai.*.messages`), so a string input stays a JSON
/// string rather than becoming the attribute's plain text.
pub fn json_text(value: &Value) -> Value {
    Value::String(value.to_string())
}

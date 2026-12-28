//! Langfuse observation values -> Laminar span attributes. A port of the
//! Python SDK's Langfuse bridge (`bridges/langfuse/translate.py` and
//! `processor.py::_translate_langfuse`), so an imported span and the same span
//! recorded live through the bridge get the same attributes; keep the two in
//! step. The API returns the values the bridge reads from `langfuse.*`
//! attributes, already decoded.

use serde_json::{Map, Value, json};

use super::super::attributes::{
    GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS, GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS, GEN_AI_USAGE_COST,
    GEN_AI_USAGE_INPUT_COST, GEN_AI_USAGE_INPUT_TOKENS, GEN_AI_USAGE_OUTPUT_COST,
    GEN_AI_USAGE_OUTPUT_TOKENS, GEN_AI_USAGE_REASONING_OUTPUT_TOKENS, LLM_USAGE_TOTAL_TOKENS,
    json_text,
};

pub type Attributes = Map<String, Value>;

/// Responses API request keys `langfuse.openai` records next to `input`.
const RESPONSES_PROMPT_KEYS: [&str; 5] = [
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
];

/// Observation types that are LLM calls (`ObservationTypeGenerationLike`).
const LLM_OBSERVATION_TYPES: [&str; 3] = ["generation", "completion", "embedding"];

pub fn is_llm(observation_type: &str) -> bool {
    LLM_OBSERVATION_TYPES.contains(&observation_type.to_lowercase().as_str())
}

/// The Laminar span type, for LLM calls and tools; other spans are left to
/// ingestion's default, as the bridge leaves them.
pub fn span_type(observation_type: &str) -> Option<&'static str> {
    if is_llm(observation_type) {
        Some("LLM")
    } else if observation_type.eq_ignore_ascii_case("tool") {
        Some("TOOL")
    } else {
        None
    }
}

/// `value` parsed as JSON when it is a JSON string, else `value`.
pub fn parse_json(value: &Value) -> Value {
    match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or_else(|_| value.clone()),
        other => other.clone(),
    }
}

fn user(content: &str) -> Value {
    json!({"role": "user", "content": content})
}

/// An LLM input split into (messages, tool definitions). Shapes
/// `langfuse.openai` records: a chat message list, or `{messages,
/// tools|functions}`; a Responses API `input` (string or items, with
/// `instructions` prepended as a system message), or `{input, tools, ...}`.
/// A bare string is a user message. None for any other shape.
pub fn genai_input(input: &Value) -> Option<(Vec<Value>, Option<Value>)> {
    let prompt = match parse_json(input) {
        Value::String(text) if text.is_empty() => return None,
        Value::String(text) => return Some((vec![user(&text)], None)),
        Value::Array(messages) => return Some((messages, None)),
        Value::Object(prompt) => prompt,
        _ => return None,
    };
    let tools = match prompt.get("tools") {
        None | Some(Value::Null) => prompt.get("functions").cloned(),
        tools => tools.cloned(),
    };
    if let Some(Value::Array(messages)) = prompt.get("messages") {
        return Some((messages.clone(), tools));
    }
    if prompt.contains_key("input")
        && prompt
            .keys()
            .all(|key| RESPONSES_PROMPT_KEYS.contains(&key.as_str()))
    {
        let mut messages = match &prompt["input"] {
            Value::String(text) => vec![user(text)],
            Value::Array(items) => items.clone(),
            _ => return None,
        };
        if let Some(instructions) = prompt.get("instructions").and_then(Value::as_str)
            && !instructions.is_empty()
        {
            messages.insert(0, json!({"role": "system", "content": instructions}));
        }
        return Some((messages, tools));
    }
    None
}

/// Tool definitions `langfuse.langchain` inlines into the messages as `tool`
/// messages with an object content, split out: OpenAI `{type: "function",
/// function}` and Anthropic `{name, input_schema}`.
pub fn split_langchain_tools(messages: Vec<Value>) -> (Vec<Value>, Vec<Value>) {
    let mut kept = Vec::new();
    let mut tools = Vec::new();
    for message in messages {
        if message.get("role").and_then(Value::as_str) == Some("tool")
            && let Some(content) = message.get("content").and_then(Value::as_object)
        {
            if content.get("type").and_then(Value::as_str) == Some("function")
                && let Some(function) = content.get("function").filter(|f| f.is_object())
            {
                tools.push(function.clone());
                continue;
            }
            if content.contains_key("input_schema") && content.contains_key("name") {
                tools.push(Value::Object(content.clone()));
                continue;
            }
        }
        kept.push(message);
    }
    (kept, tools)
}

/// An LLM output as a list of messages: one message (chat), a bare string
/// (streamed chat text), or Responses API items (a list, or the only item).
pub fn genai_output(output: &Value) -> Option<Vec<Value>> {
    match parse_json(output) {
        Value::Array(items) => Some(items),
        item @ Value::Object(_) => Some(vec![item]),
        Value::String(text) if !text.is_empty() => {
            Some(vec![json!({"role": "assistant", "content": text})])
        }
        _ => None,
    }
}

/// OTel GenAI semconv messages (`{role, parts}`), which OpenLLMetry
/// instrumentations exporting to Langfuse record. Ingestion reads them as
/// they are, and the live bridge forwards them untranslated.
pub fn is_semconv(messages: &[Value]) -> bool {
    !messages.is_empty()
        && messages.iter().all(|message| {
            message.get("parts").is_some_and(Value::is_array) && message.get("content").is_none()
        })
}

fn sum_fields(details: &Map<String, Value>, keep: impl Fn(&str) -> bool) -> Option<f64> {
    let values: Vec<f64> = details
        .iter()
        .filter(|(key, _)| keep(key))
        .filter_map(|(_, value)| value.as_f64())
        .collect();
    (!values.is_empty()).then(|| values.iter().sum())
}

fn is_input_key(key: &str) -> bool {
    matches!(key, "input" | "prompt_tokens" | "input_tokens") || key.starts_with("input_")
}

fn is_output_key(key: &str) -> bool {
    matches!(key, "output" | "completion_tokens" | "output_tokens") || key.starts_with("output_")
}

/// Usage and cost attributes from `usageDetails` / `costDetails`.
///
/// Langfuse's details are additive: `input` excludes cached tokens, which
/// come as separate `input_*` keys (`input_cached_tokens`,
/// `input_cache_read`, ...), and the same for `output_*` (reasoning).
/// Laminar's input tokens include cached ones, so the totals are sums.
pub fn usage_attributes(usage: &Value, cost: &Value) -> Attributes {
    let mut out = Attributes::new();
    if let Some(details) = parse_json(usage).as_object() {
        let input = sum_fields(details, is_input_key);
        let output = sum_fields(details, is_output_key);
        let mut total = sum_fields(details, |key| matches!(key, "total" | "total_tokens"));
        let cache_read = sum_fields(details, |key| {
            key.starts_with("input_") && (key.contains("cache_read") || key.contains("cached"))
        });
        let cache_write = sum_fields(details, |key| {
            key.starts_with("input_")
                && (key.contains("cache_creation") || key.contains("cache_write"))
        });
        let reasoning = sum_fields(details, |key| {
            key.starts_with("output_") && key.contains("reasoning")
        });
        if total.is_none() && (input.is_some() || output.is_some()) {
            total = Some(input.unwrap_or_default() + output.unwrap_or_default());
        }
        for (name, value) in [
            (GEN_AI_USAGE_INPUT_TOKENS, input),
            (GEN_AI_USAGE_OUTPUT_TOKENS, output),
            (LLM_USAGE_TOTAL_TOKENS, total),
            (GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS, cache_read),
            (GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS, cache_write),
            (GEN_AI_USAGE_REASONING_OUTPUT_TOKENS, reasoning),
        ] {
            if let Some(value) = value {
                out.insert(name.to_string(), json!(value as i64));
            }
        }
    }
    if let Some(details) = parse_json(cost).as_object() {
        let input = sum_fields(details, |key| key == "input" || key.starts_with("input_"));
        let output = sum_fields(details, |key| key == "output" || key.starts_with("output_"));
        let mut total = sum_fields(details, |key| key == "total");
        if total.is_none() && (input.is_some() || output.is_some()) {
            total = Some(input.unwrap_or_default() + output.unwrap_or_default());
        }
        for (name, value) in [
            (GEN_AI_USAGE_INPUT_COST, input),
            (GEN_AI_USAGE_OUTPUT_COST, output),
            (GEN_AI_USAGE_COST, total),
        ] {
            if let Some(value) = value {
                out.insert(name.to_string(), json!(value));
            }
        }
    }
    out
}

/// The first non-empty id, like Langfuse's server. A number counts, as its
/// text.
pub fn first_string<'a>(values: impl IntoIterator<Item = Option<&'a Value>>) -> Option<String> {
    values.into_iter().flatten().find_map(|value| match value {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    })
}

/// Tags the way Langfuse's server reads them: a list, a JSON list (the
/// `langfuse_tags` metadata key), a comma-separated string, or one tag.
pub fn tags(value: &Value) -> Option<Vec<String>> {
    let mut parsed = parse_json(value);
    // A JSON list in a JSON-encoded (langfuse 5) metadata value.
    if let Value::String(text) = &parsed
        && text.trim().starts_with('[')
    {
        parsed = parse_json(&parsed);
    }
    let tags: Vec<String> = match (&parsed, value) {
        (Value::Array(items), _) => items
            .iter()
            .filter(|tag| !tag.is_null())
            .map(|tag| match tag {
                Value::String(s) => s.clone(),
                other => python_str(other),
            })
            .collect(),
        (parsed, Value::String(raw)) => parsed
            .as_str()
            .unwrap_or(raw)
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_string)
            .collect(),
        _ => return None,
    };
    let mut kept: Vec<String> = Vec::new();
    for tag in tags {
        if !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    (!kept.is_empty()).then_some(kept)
}

/// Python's `str()` of a JSON scalar, for tags that aren't strings.
fn python_str(value: &Value) -> String {
    match value {
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        other => other.to_string(),
    }
}

/// A metadata value as a Laminar attribute value: scalars as they are, the
/// rest as JSON text.
pub fn metadata_value(value: &Value) -> Option<Value> {
    match value {
        Value::Null => None,
        scalar @ (Value::String(_) | Value::Bool(_) | Value::Number(_)) => Some(scalar.clone()),
        other => Some(json_text(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_split_into_messages_and_tools() {
        let chat = json!(
            r#"{"messages": [{"role": "user", "content": "hi"}], "tools": [{"type": "function"}]}"#
        );
        let (messages, tools) = genai_input(&chat).unwrap();
        assert_eq!(messages, vec![json!({"role": "user", "content": "hi"})]);
        assert_eq!(tools, Some(json!([{"type": "function"}])));

        let responses = json!(r#"{"input": "hi", "instructions": "be brief"}"#);
        let (messages, _) = genai_input(&responses).unwrap();
        assert_eq!(
            messages[0],
            json!({"role": "system", "content": "be brief"})
        );
        assert_eq!(messages[1], json!({"role": "user", "content": "hi"}));

        assert_eq!(genai_input(&json!("hello")).unwrap().0, vec![user("hello")]);
        // A manual prompt object stays raw.
        assert!(genai_input(&json!(r#"{"prompt": "x", "input": "y"}"#)).is_none());
        assert!(genai_input(&json!("")).is_none());
    }

    #[test]
    fn langchain_tool_messages_become_definitions() {
        let (messages, tools) = split_langchain_tools(vec![
            json!({"role": "user", "content": "hi"}),
            json!({"role": "tool", "content": {"type": "function", "function": {"name": "a"}}}),
            json!({"role": "tool", "content": {"name": "b", "input_schema": {}}}),
            json!({"role": "tool", "content": "result", "tool_call_id": "c"}),
        ]);
        assert_eq!(messages.len(), 2);
        assert_eq!(
            tools,
            vec![
                json!({"name": "a"}),
                json!({"name": "b", "input_schema": {}})
            ]
        );
    }

    #[test]
    fn usage_details_are_summed() {
        let usage = usage_attributes(
            &json!({"input": 9, "input_cached_tokens": 2, "input_cache_creation": 1, "output": 5, "output_reasoning_tokens": 3}),
            &json!({"input": 0.01, "output": 0.02}),
        );
        assert_eq!(usage[GEN_AI_USAGE_INPUT_TOKENS], json!(12));
        assert_eq!(usage[GEN_AI_USAGE_OUTPUT_TOKENS], json!(8));
        assert_eq!(usage[LLM_USAGE_TOTAL_TOKENS], json!(20));
        assert_eq!(usage[GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS], json!(2));
        assert_eq!(usage[GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS], json!(1));
        assert_eq!(usage[GEN_AI_USAGE_REASONING_OUTPUT_TOKENS], json!(3));
        assert!((usage[GEN_AI_USAGE_COST].as_f64().unwrap() - 0.03).abs() < 1e-12);
        assert!(usage_attributes(&json!({}), &Value::Null).is_empty());
    }

    #[test]
    fn tags_parse_like_langfuse() {
        assert_eq!(
            tags(&json!(["a", "b", "a"])),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(
            tags(&json!(r#"["a","b"]"#)),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(tags(&json!("a, b")), Some(vec!["a".into(), "b".into()]));
        assert_eq!(tags(&json!([])), None);
        assert_eq!(tags(&json!(5)), None);
    }

    #[test]
    fn ids_take_the_first_non_empty_value() {
        assert_eq!(
            first_string([Some(&json!("")), None, Some(&json!(12345))]),
            Some("12345".to_string())
        );
        assert_eq!(first_string([Some(&Value::Null)]), None);
    }
}

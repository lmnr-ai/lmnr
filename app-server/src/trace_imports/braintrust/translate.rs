//! Braintrust span rows -> Laminar span attributes. A port of the Python
//! SDK's Braintrust bridge (`bridges/braintrust/translate.py`), so an imported
//! span and the same span recorded live through the bridge get the same
//! attributes; keep the two in step.

use serde_json::{Map, Value, json};

use super::super::{
    attributes::{
        ASSOCIATION_SESSION_ID, ASSOCIATION_TAGS, ASSOCIATION_USER_ID, GEN_AI_INPUT_MESSAGES,
        GEN_AI_OUTPUT_MESSAGES, GEN_AI_REQUEST_MODEL, GEN_AI_RESPONSE_MODEL, GEN_AI_SYSTEM,
        GEN_AI_TOOL_DEFINITIONS, GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS,
        GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS, GEN_AI_USAGE_COST, GEN_AI_USAGE_INPUT_TOKENS,
        GEN_AI_USAGE_OUTPUT_TOKENS, GEN_AI_USAGE_REASONING_OUTPUT_TOKENS, LLM_USAGE_TOTAL_TOKENS,
        SPAN_INPUT, SPAN_OUTPUT, json_text, model_parameter_attributes, provider_name,
    },
    messages::{normalize_messages, truthy},
};

pub type Attributes = Map<String, Value>;

/// The Braintrust attributes Laminar keeps next to the converted ones.
pub const BRAINTRUST_METADATA: &str = "braintrust.metadata";
pub const BRAINTRUST_METRICS: &str = "braintrust.metrics";
pub const BRAINTRUST_SCORES: &str = "braintrust.scores";

/// Braintrust has no session or user field. These metadata keys are the
/// conventional ones (the same LangSmith reads as a thread / user).
const SESSION_METADATA_KEYS: [&str; 3] = ["session_id", "thread_id", "conversation_id"];
const USER_METADATA_KEY: &str = "user_id";

/// Metadata an LLM integration writes that becomes GenAI attributes.
const LLM_METADATA_KEYS: [&str; 5] = [
    "model",
    "provider",
    "tools",
    "response_model",
    "invocation_params",
];

/// Keys LangChain and LangGraph add to the run's config metadata, which
/// Braintrust's LangChain handler keeps under `metadata`.
const LANGCHAIN_INTERNAL_PREFIXES: [&str; 5] = ["ls_", "lc_", "langgraph_", "checkpoint_", "__"];

/// `metrics` keys -> Laminar usage attributes. Braintrust's `prompt_tokens`
/// already counts cached and cache-creation tokens, and `completion_tokens`
/// reasoning ones, like Laminar's. `total_tokens` is the LangChain handler's
/// copy of `tokens`.
const TOKEN_METRICS: [(&str, &str); 7] = [
    ("prompt_tokens", GEN_AI_USAGE_INPUT_TOKENS),
    ("completion_tokens", GEN_AI_USAGE_OUTPUT_TOKENS),
    ("tokens", LLM_USAGE_TOTAL_TOKENS),
    ("total_tokens", LLM_USAGE_TOTAL_TOKENS),
    ("prompt_cached_tokens", GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS),
    (
        "prompt_cache_creation_tokens",
        GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS,
    ),
    (
        "completion_reasoning_tokens",
        GEN_AI_USAGE_REASONING_OUTPUT_TOKENS,
    ),
];
/// Timing metrics become the span's own start / end.
const TIME_METRICS: [&str; 2] = ["start", "end"];
const COST_METRIC: &str = "estimated_cost";

pub fn is_llm(braintrust_type: Option<&str>) -> bool {
    braintrust_type == Some("llm")
}

fn is_tool(braintrust_type: Option<&str>) -> bool {
    braintrust_type == Some("tool")
}

pub fn span_type(braintrust_type: Option<&str>) -> &'static str {
    if is_llm(braintrust_type) {
        "LLM"
    } else if is_tool(braintrust_type) {
        "TOOL"
    } else {
        "DEFAULT"
    }
}

/// Whether Braintrust's LangChain handler recorded the span.
fn is_langchain(metadata: &Map<String, Value>) -> bool {
    metadata
        .get("braintrust")
        .and_then(|stamp| stamp.get("integration_name"))
        .and_then(Value::as_str)
        .is_some_and(|name| name.starts_with("langchain"))
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|s| !s.is_empty())
}

// --- messages ------------------------------------------------------------------

/// An OpenAI chat choice (`{index, message, finish_reason}`), not a message.
fn is_choice(item: &Value) -> bool {
    item.as_object().is_some_and(|entry| {
        !entry.contains_key("role") && entry.get("message").is_some_and(Value::is_object)
    })
}

fn langchain_role(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "human" => "user",
        "ai" => "assistant",
        "system" => "system",
        "developer" => "developer",
        "tool" | "function" => "tool",
        // `ChatMessage` carries its own role.
        "chat" => "user",
        _ => return None,
    })
}

/// A LangChain message as Braintrust's LangChain handler logs it
/// (`{type: "human" | "ai" | "tool", content, tool_calls, ...}`) as a
/// `{role, content, ...}` object; other values as they are.
fn langchain_message(message: &Value) -> Value {
    let Some(msg) = message.as_object() else {
        return message.clone();
    };
    let kind = msg.get("type").and_then(Value::as_str);
    let role = match kind.and_then(langchain_role) {
        Some(role) if !msg.contains_key("role") => role,
        _ => return message.clone(),
    };
    let mut out = Map::new();
    out.insert("role".to_string(), json!(role));
    out.insert(
        "content".to_string(),
        msg.get("content").cloned().unwrap_or_default(),
    );
    if let Some(tool_calls) = msg
        .get("tool_calls")
        .filter(|calls| calls.as_array().is_some_and(|calls| !calls.is_empty()))
    {
        out.insert("tool_calls".to_string(), tool_calls.clone());
    }
    if let Some(id) = msg.get("tool_call_id").filter(|id| !id.is_null()) {
        out.insert("tool_call_id".to_string(), id.clone());
    }
    Value::Object(out)
}

fn langchain_messages(items: &[Value]) -> Vec<Value> {
    items.iter().map(langchain_message).collect()
}

fn user(content: &Value) -> Value {
    json!({"role": "user", "content": content})
}

fn assistant(content: &Value) -> Value {
    json!({"role": "assistant", "content": content})
}

/// An LLM span's input as a message list, before `normalize_messages`.
///
/// Braintrust's integrations log the request messages themselves: OpenAI chat
/// messages, Responses API items, Anthropic messages (with `system` appended
/// as a system message). The LangChain handler logs LangChain messages, one
/// list per prompt of the batch (the first is used). Hand-written LLM spans
/// may log a string or `{messages}` / `{prompt}`. None for anything else.
pub fn llm_input(value: &Value) -> Option<Vec<Value>> {
    if let Value::String(text) = value {
        return (!text.is_empty()).then(|| vec![user(value)]);
    }
    if let Value::Array(items) = value {
        let mut listed = items;
        if !listed.is_empty() && listed.iter().all(Value::is_array) {
            listed = listed[0].as_array()?;
        }
        if listed.is_empty() {
            return None;
        }
        if listed.iter().all(Value::is_string) {
            // LangChain completion models: one prompt string per batch item.
            return Some(vec![user(&listed[0])]);
        }
        return listed
            .iter()
            .all(Value::is_object)
            .then(|| langchain_messages(listed));
    }
    let data = value.as_object()?;
    if let Some(messages) = data.get("messages").and_then(Value::as_array) {
        return Some(langchain_messages(messages));
    }
    match data.get("prompt") {
        Some(prompt @ Value::String(text)) if !text.is_empty() => Some(vec![user(prompt)]),
        _ => None,
    }
}

/// An LLM span's output as a message list, before `normalize_messages`.
///
/// Shapes: a list of OpenAI chat choices (`wrap_openai`, also its reduced
/// stream), Responses API output items, an Anthropic message
/// (`{role, content: [blocks], model, stop_reason}`), a message list, a
/// `{choices}` completion, LangChain `{generations}` or a string.
pub fn llm_output(value: &Value) -> Option<Vec<Value>> {
    if let Value::String(text) = value {
        return (!text.is_empty()).then(|| vec![assistant(value)]);
    }
    let data = value.as_object();
    if let Some(generations) = data.and_then(|data| data.get("generations")) {
        let first = generations
            .as_array()
            .and_then(|generations| generations.first());
        let batch: Vec<&Value> = match first {
            Some(Value::Array(batch)) => batch.iter().collect(),
            Some(other) => vec![other],
            None => Vec::new(),
        };
        let mut messages = Vec::new();
        for generation in batch {
            if let Some(message) = generation.get("message").filter(|m| m.is_object()) {
                let mut message = langchain_message(message);
                message["role"] = json!("assistant");
                messages.push(message);
            } else if let Some(text) = generation.get("text").filter(|t| t.is_string()) {
                messages.push(assistant(text));
            }
        }
        return (!messages.is_empty()).then_some(messages);
    }
    let listed = value.as_array().or(data
        .and_then(|data| data.get("choices"))
        .and_then(Value::as_array));
    if let Some(listed) = listed {
        if listed.is_empty() {
            return None;
        }
        if listed.iter().all(is_choice) {
            return Some(listed.iter().map(|item| item["message"].clone()).collect());
        }
        return listed
            .iter()
            .all(Value::is_object)
            .then(|| langchain_messages(listed));
    }
    let data = data?;
    if data.contains_key("role") || data.contains_key("tool_calls") {
        return Some(vec![value.clone()]);
    }
    match data.get("content") {
        Some(content @ (Value::String(_) | Value::Array(_))) => Some(vec![assistant(content)]),
        _ => None,
    }
}

fn is_system(message: &Value) -> bool {
    message.get("role").and_then(Value::as_str) == Some("system")
}

/// System messages before the conversation. Braintrust's Anthropic
/// integrations append the request's `system` after the messages; Anthropic
/// has no system messages inside a conversation, so moving them is safe.
fn system_first(messages: Vec<Value>) -> Vec<Value> {
    let (mut system, rest): (Vec<Value>, Vec<Value>) = messages.into_iter().partition(is_system);
    system.extend(rest);
    system
}

/// `gen_ai.input.messages` for an LLM span with a recognized input,
/// `lmnr.span.input` otherwise. `metadata.instructions` is a Responses call's
/// system prompt, which the JS wrapper keeps out of `input`.
pub fn input_attributes(
    braintrust_type: Option<&str>,
    value: &Value,
    metadata: &Map<String, Value>,
) -> Attributes {
    let mut out = Attributes::new();
    if value.is_null() {
        return out;
    }
    if is_llm(braintrust_type)
        && let Some(mut messages) = llm_input(value)
    {
        if metadata.get("provider").and_then(Value::as_str) == Some("anthropic") {
            messages = system_first(messages);
        }
        if let Some(instructions) = non_empty_str(metadata.get("instructions"))
            && messages.first().is_some_and(|first| !is_system(first))
        {
            messages.insert(0, json!({"role": "system", "content": instructions}));
        }
        out.insert(
            GEN_AI_INPUT_MESSAGES.to_string(),
            json_text(&Value::Array(normalize_messages(&messages, false))),
        );
        return out;
    }
    out.insert(SPAN_INPUT.to_string(), json_text(value));
    out
}

/// `gen_ai.output.messages` for an LLM span with a recognized output,
/// `lmnr.span.output` otherwise.
pub fn output_attributes(braintrust_type: Option<&str>, value: &Value) -> Attributes {
    let mut out = Attributes::new();
    if value.is_null() {
        return out;
    }
    if is_llm(braintrust_type)
        && let Some(messages) = llm_output(value)
    {
        out.insert(
            GEN_AI_OUTPUT_MESSAGES.to_string(),
            json_text(&Value::Array(normalize_messages(&messages, true))),
        );
        return out;
    }
    out.insert(SPAN_OUTPUT.to_string(), json_text(value));
    out
}

// --- model, provider, usage ------------------------------------------------------

/// Model, provider, tool definitions and request parameters of an LLM span,
/// from the metadata Braintrust's integrations write; and the metadata left
/// over.
pub fn llm_attributes(
    metadata: &Map<String, Value>,
    output: &Value,
) -> (Attributes, Map<String, Value>) {
    let mut out = Attributes::new();
    let params = metadata.get("invocation_params").and_then(Value::as_object);
    let mut model = metadata.get("model");
    let mut response_model = metadata.get("response_model");
    let requested = params.and_then(|params| {
        Some(params.get("model"))
            .flatten()
            .filter(|model| truthy(model))
            .or(params.get("model_name"))
    });
    if let Some(requested) = requested.filter(|r| r.as_str().is_some_and(|r| !r.is_empty())) {
        // The LangChain handler: `model` is the one that answered.
        response_model = model;
        model = Some(requested);
    }
    if let Some(model) = non_empty_str(model) {
        out.insert(GEN_AI_REQUEST_MODEL.to_string(), json!(model));
    }
    if !response_model.is_some_and(Value::is_string) {
        // Anthropic's message (the output) names the model that answered.
        response_model = output.get("model");
    }
    if let Some(response_model) = non_empty_str(response_model) {
        out.insert(GEN_AI_RESPONSE_MODEL.to_string(), json!(response_model));
    }
    if let Some(provider) = non_empty_str(metadata.get("provider")) {
        out.insert(GEN_AI_SYSTEM.to_string(), json!(provider_name(provider)));
    }
    if let Some(tools) = metadata
        .get("tools")
        .filter(|tools| tools.as_array().is_some_and(|tools| !tools.is_empty()))
    {
        out.insert(GEN_AI_TOOL_DEFINITIONS.to_string(), json_text(tools));
    }
    // The request parameters: the wrappers log them as metadata, the
    // LangChain handler as `invocation_params`.
    if let Some(params) = params {
        out.extend(model_parameter_attributes(params).0);
    }
    let unmapped: Map<String, Value> = metadata
        .iter()
        .filter(|(key, _)| !LLM_METADATA_KEYS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let (mapped, rest) = model_parameter_attributes(&unmapped);
    for (key, value) in mapped {
        out.entry(key).or_insert(value);
    }
    (out, rest)
}

fn number(value: Option<&Value>) -> Option<&serde_json::Number> {
    match value? {
        Value::Number(n) => Some(n),
        _ => None,
    }
}

/// A metric as Python's `int()` reads it: floats truncate.
fn as_int(n: &serde_json::Number) -> i64 {
    n.as_i64()
        .unwrap_or_else(|| n.as_f64().unwrap_or_default() as i64)
}

/// Token counts and cost from `metrics`; other metrics (time to first token,
/// ...) are kept as `braintrust.metrics`.
pub fn metrics_attributes(metrics: &Map<String, Value>) -> Attributes {
    let mut out = Attributes::new();
    for (key, attribute) in TOKEN_METRICS {
        if let Some(n) = number(metrics.get(key)) {
            out.insert(attribute.to_string(), json!(as_int(n)));
        }
    }
    let input = out.get(GEN_AI_USAGE_INPUT_TOKENS).and_then(Value::as_i64);
    let output = out.get(GEN_AI_USAGE_OUTPUT_TOKENS).and_then(Value::as_i64);
    if !out.contains_key(LLM_USAGE_TOTAL_TOKENS) && (input.is_some() || output.is_some()) {
        out.insert(
            LLM_USAGE_TOTAL_TOKENS.to_string(),
            json!(input.unwrap_or(0) + output.unwrap_or(0)),
        );
    }
    if let Some(cost) = number(metrics.get(COST_METRIC)).and_then(|n| n.as_f64()) {
        out.insert(GEN_AI_USAGE_COST.to_string(), json!(cost));
    }
    let rest: Map<String, Value> = metrics
        .iter()
        .filter(|(key, _)| {
            let key = key.as_str();
            !TOKEN_METRICS.iter().any(|(metric, _)| *metric == key)
                && !TIME_METRICS.contains(&key)
                && key != COST_METRIC
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if !rest.is_empty() {
        out.insert(
            BRAINTRUST_METRICS.to_string(),
            json_text(&Value::Object(rest)),
        );
    }
    out
}

// --- session, user, tags, metadata -------------------------------------------------

/// A metadata value as an id: non-empty strings and numbers.
fn metadata_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Session, user, tags and, when `trace_metadata`, Laminar trace metadata;
/// and the metadata left over.
///
/// The conventional metadata keys (`session_id` / `thread_id` /
/// `conversation_id`, `user_id`) become Laminar's on any span. A root span's
/// metadata is what Braintrust filters traces by, so it becomes Laminar trace
/// metadata.
pub fn association_attributes(
    metadata: &Map<String, Value>,
    tags: &Value,
    trace_metadata: bool,
) -> (Attributes, Map<String, Value>) {
    let mut out = Attributes::new();
    // The user's metadata. For the LangChain handler, the run's config
    // metadata, without what LangChain and LangGraph add.
    let mut rest: Map<String, Value> = if is_langchain(metadata) {
        metadata
            .get("metadata")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(key, _)| {
                !LANGCHAIN_INTERNAL_PREFIXES
                    .iter()
                    .any(|prefix| key.starts_with(prefix))
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    } else {
        metadata.clone()
    };
    if let Some(session) = SESSION_METADATA_KEYS
        .iter()
        .find_map(|key| metadata_text(rest.get(*key)))
    {
        out.insert(ASSOCIATION_SESSION_ID.to_string(), json!(session));
    }
    if let Some(user) = metadata_text(rest.get(USER_METADATA_KEY)) {
        out.insert(ASSOCIATION_USER_ID.to_string(), json!(user));
    }
    for key in SESSION_METADATA_KEYS.iter().chain([&USER_METADATA_KEY]) {
        rest.remove(*key);
    }

    let mut kept: Vec<&str> = Vec::new();
    for tag in tags
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !tag.is_empty() && !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    if !kept.is_empty() {
        out.insert(ASSOCIATION_TAGS.to_string(), json!(kept));
    }

    if trace_metadata {
        for (key, value) in std::mem::take(&mut rest) {
            let value = match value {
                Value::Null => continue,
                scalar @ (Value::String(_) | Value::Bool(_) | Value::Number(_)) => scalar,
                other => json_text(&other),
            };
            out.insert(format!("lmnr.association.properties.metadata.{key}"), value);
        }
    }
    (out, rest)
}

// --- tools -------------------------------------------------------------------------

/// A tool span's identity, as Laminar's own instrumentations record it, so
/// consumers that key TOOL spans by these (lmnr-atif) find them.
pub fn tool_attributes(
    braintrust_type: Option<&str>,
    name: &str,
    metadata: &Map<String, Value>,
) -> Attributes {
    let mut out = Attributes::new();
    if !is_tool(braintrust_type) {
        return out;
    }
    out.insert("gen_ai.operation.name".to_string(), json!("execute_tool"));
    out.insert("gen_ai.tool.name".to_string(), json!(name));
    out.insert("gen_ai.tool.type".to_string(), json!("function"));
    if let Some(id) = non_empty_str(metadata.get("tool_call_id")) {
        out.insert("gen_ai.tool.call.id".to_string(), json!(id));
    }
    out
}

// --- errors ------------------------------------------------------------------------

/// A traceback's header, also an exception group's (`+ Exception Group
/// Traceback`, its lines prefixed with `|`).
fn is_traceback_header(line: &str) -> bool {
    let line = line.strip_prefix("+ Exception Group ").unwrap_or(line);
    line.starts_with("Traceback (most recent call last)")
}

/// The exception lines of a Python traceback: after the last header (a
/// chained exception's traceback comes first), its first unindented line
/// after the indented frames is `Type: message` (or `Type`), and every line
/// after it is the rest of a multi-line message or an `add_note` note. An
/// exception group's block is its `|` lines, before its sub-exceptions.
fn traceback_exception<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let start = lines
        .iter()
        .rposition(|line| is_traceback_header(line.trim()))
        .unwrap_or_default();
    let mut block: Vec<&str> = lines[start + 1..].to_vec();
    if lines[start].trim().starts_with('+') {
        block = block
            .into_iter()
            .map_while(|line| {
                let rest = line.trim_start().strip_prefix('|')?;
                Some(rest.strip_prefix(' ').unwrap_or(rest))
            })
            .collect();
    }
    match block
        .iter()
        .position(|line| !line.starts_with(char::is_whitespace))
    {
        Some(i) => block[i..].to_vec(),
        None => lines[lines.len() - 1..].to_vec(),
    }
}

/// `Type` or `Type: message`, as `^([A-Za-z_][\w.]*)(?::\s?(.*))?$`: the type,
/// and the message when there is a colon.
fn exception_line(head: &str) -> Option<(&str, Option<&str>)> {
    let end = head
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
        .unwrap_or(head.len());
    let name = &head[..end];
    if !name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        return None;
    }
    let rest = &head[end..];
    if rest.is_empty() {
        return Some((name, None));
    }
    let message = rest.strip_prefix(':')?;
    let message = message.strip_prefix(char::is_whitespace).unwrap_or(message);
    Some((name, Some(message)))
}

/// An `exception` event's attributes from a row's `error`.
///
/// Python's `@traced` records the formatted traceback, which ends with the
/// exception: `Type: message` (or just `Type`), then the rest of a
/// multi-line message and any notes. JS records the error's message, or its
/// stack, which starts with `Type: message` (or `Type`) before its `at ...`
/// frames. Anything else is the message.
pub fn exception_attributes(error: &Value) -> Attributes {
    let mut out = Attributes::new();
    let Some(error) = error.as_str() else {
        out.insert("exception.type".to_string(), json!("Error"));
        out.insert("exception.message".to_string(), json_text(error));
        return out;
    };
    let text = error.trim();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let Some(first) = lines.first() else {
        out.insert("exception.type".to_string(), json!("Error"));
        out.insert("exception.message".to_string(), json!(""));
        return out;
    };
    let (head, rest, is_stack) = if is_traceback_header(first) {
        let exception = traceback_exception(&lines);
        (exception[0], exception[1..].to_vec(), true)
    } else {
        let is_stack = lines
            .get(1)
            .is_some_and(|line| line.trim().starts_with("at "));
        (*first, Vec::new(), is_stack)
    };
    let head = head.trim();
    let (mut exception_type, mut message) = ("Error", head);
    match exception_line(head) {
        Some((name, Some(text))) => {
            exception_type = name;
            message = text.trim();
        }
        // A bare type name is one only in a stack; alone it is a message.
        Some((name, None)) if is_stack => {
            exception_type = name;
            message = "";
        }
        _ => {}
    }
    let message = std::iter::once(message)
        .chain(rest)
        .collect::<Vec<_>>()
        .join("\n");
    out.insert("exception.type".to_string(), json!(exception_type));
    out.insert("exception.message".to_string(), json!(message.trim()));
    if lines.len() > 1 {
        out.insert("exception.stacktrace".to_string(), json!(text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exception(error: &str) -> (String, String) {
        let attributes = exception_attributes(&json!(error));
        (
            attributes["exception.type"].as_str().unwrap().to_string(),
            attributes["exception.message"]
                .as_str()
                .unwrap()
                .to_string(),
        )
    }

    #[test]
    fn exceptions_from_tracebacks_and_stacks() {
        let chained = "Traceback (most recent call last):\n  File \"a.py\", line 1, in f\n    g()\nKeyError: 'x'\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"a.py\", line 3, in f\n    raise ValueError(\"bad\\nworse\")\nValueError: bad\nworse\nsome note";
        assert_eq!(
            exception(chained),
            (
                "ValueError".to_string(),
                "bad\nworse\nsome note".to_string()
            )
        );
        let group = "  + Exception Group Traceback (most recent call last):\n  |   File \"a.py\", line 1, in <module>\n  | ExceptionGroup: boom (1 sub-exception)\n  +-+---------------- 1 ----------------\n    | Traceback (most recent call last):\n    | ValueError: inner";
        assert_eq!(
            exception(group),
            (
                "ExceptionGroup".to_string(),
                "boom (1 sub-exception)".to_string()
            )
        );
        assert_eq!(
            exception("TypeError: x is undefined\n    at f (a.js:1:2)"),
            ("TypeError".to_string(), "x is undefined".to_string())
        );
        assert_eq!(
            exception("AbortError\n    at f (a.js:1:2)"),
            ("AbortError".to_string(), String::new())
        );
        assert_eq!(
            exception("Something went wrong"),
            ("Error".to_string(), "Something went wrong".to_string())
        );
        assert_eq!(
            exception("Timeout"),
            ("Error".to_string(), "Timeout".to_string())
        );
    }

    #[test]
    fn langchain_metadata_keeps_only_the_users_keys() {
        let metadata = json!({
            "braintrust": {"integration_name": "langchain-py"},
            "run_id": "r1",
            "metadata": {"thread_id": "t1", "team": "a", "langgraph_node": "n", "ls_provider": "openai"}
        });
        let (association, rest) =
            association_attributes(metadata.as_object().unwrap(), &json!(["x", "x", ""]), false);
        assert_eq!(association[ASSOCIATION_SESSION_ID], json!("t1"));
        assert_eq!(association[ASSOCIATION_TAGS], json!(["x"]));
        assert_eq!(Value::Object(rest), json!({"team": "a"}));
    }
}

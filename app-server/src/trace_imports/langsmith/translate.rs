//! LangSmith run payloads -> Laminar span attributes. A port of the Python
//! SDK's LangSmith bridge (`bridges/langsmith/translate.py`, with the
//! `langsmith_metadata.py`, `reasoning.py` and LangChain `chain_state.py`
//! helpers it uses), so an imported run and the same run recorded live
//! through the bridge get the same attributes; keep the two in step.

use serde_json::{Map, Value, json};

use super::super::{
    attributes::{
        ASSOCIATION_SESSION_ID, ASSOCIATION_TAGS, ASSOCIATION_USER_ID, GEN_AI_INPUT_MESSAGES,
        GEN_AI_OUTPUT_MESSAGES, GEN_AI_REQUEST_EFFORT, GEN_AI_REQUEST_MAX_TOKENS,
        GEN_AI_REQUEST_MODEL, GEN_AI_REQUEST_REASONING_LEVEL, GEN_AI_REQUEST_STOP_SEQUENCES,
        GEN_AI_REQUEST_TEMPERATURE, GEN_AI_REQUEST_THINKING_BUDGET, GEN_AI_REQUEST_THINKING_LEVEL,
        GEN_AI_REQUEST_THINKING_TYPE, GEN_AI_RESPONSE_FINISH_REASONS, GEN_AI_RESPONSE_ID,
        GEN_AI_RESPONSE_MODEL, GEN_AI_SYSTEM, GEN_AI_TOOL_DEFINITIONS,
        GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS, GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS,
        GEN_AI_USAGE_COST, GEN_AI_USAGE_INPUT_COST, GEN_AI_USAGE_INPUT_TOKENS,
        GEN_AI_USAGE_OUTPUT_COST, GEN_AI_USAGE_OUTPUT_TOKENS, GEN_AI_USAGE_REASONING_OUTPUT_TOKENS,
        LLM_USAGE_TOTAL_TOKENS, SPAN_INPUT, SPAN_OUTPUT, json_text, model_parameter_attributes,
    },
    messages::{normalize_messages, truthy},
};

pub type Attributes = Map<String, Value>;

/// Nested LangChain runs that only glue steps together; the LangChain
/// instrumentation records no span for them either.
const GLUE_RUN_NAMES: [&str; 2] = ["RunnableSequence", "RunnableLambda"];
/// A run LangSmith's UI hides, e.g. LangGraph's `__start__` node.
const HIDDEN_TAG: &str = "langsmith:hidden";
/// Metadata keys LangSmith reads as a thread id, in its order.
const SESSION_METADATA_KEYS: [&str; 3] = ["session_id", "thread_id", "conversation_id"];

/// Graph state keys known to hold small values; everything else is dropped
/// from chain spans.
const SMALL_STATE_KEYS: [&str; 15] = [
    "maxSteps",
    "max_steps",
    "stepsTaken",
    "steps_taken",
    "executionId",
    "execution_id",
    "tokenUsage",
    "token_usage",
    "startTime",
    "start_time",
    "timeout",
    "pendingWakeUp",
    "pending_wake_up",
    "pendingContinuation",
    "pending_continuation",
];
const SMALL_PROMPT_KEYS: [&str; 5] = [
    "model",
    "fallbackModel",
    "fallback_model",
    "thinkingEffort",
    "thinking_effort",
];

pub fn is_llm(run_type: &str) -> bool {
    matches!(run_type, "llm" | "embedding")
}

fn is_tool(run_type: &str) -> bool {
    run_type == "tool"
}

pub fn span_type(run_type: &str) -> &'static str {
    if is_llm(run_type) {
        "LLM"
    } else if is_tool(run_type) {
        "TOOL"
    } else {
        "DEFAULT"
    }
}

/// Whether LangChain's tracer recorded the run (LangChain, LangGraph): it
/// stamps its own runtime over LangSmith's.
pub fn is_langchain_run(extra: &Value) -> bool {
    extra
        .pointer("/runtime/library")
        .and_then(Value::as_str)
        .is_some_and(|library| library.starts_with("langchain"))
}

/// A LangChain run recorded through the LangChain instrumentation's chain
/// callbacks: graphs, nodes, sequences, prompt templates, output parsers.
pub fn is_chain_like(run_type: &str, is_langchain: bool) -> bool {
    is_langchain && !(is_llm(run_type) || is_tool(run_type) || run_type == "retriever")
}

/// Runs left out of Laminar's tree when nested, their children moving up to
/// the nearest recorded ancestor.
pub fn is_glue_run(name: &str, tags: &Value, is_langchain: bool) -> bool {
    let hidden = tags
        .as_array()
        .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(HIDDEN_TAG)));
    hidden || (is_langchain && GLUE_RUN_NAMES.contains(&name))
}

// --- messages ----------------------------------------------------------------

fn lc_role_by_type(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "human" => "user",
        "ai" => "assistant",
        "system" => "system",
        "developer" => "developer",
        "tool" | "function" => "tool",
        _ => return None,
    })
}

fn lc_role_by_class(class: &str) -> Option<&'static str> {
    Some(match class {
        "HumanMessage" | "HumanMessageChunk" => "user",
        "AIMessage" | "AIMessageChunk" => "assistant",
        "SystemMessage" | "SystemMessageChunk" => "system",
        "ToolMessage" | "ToolMessageChunk" | "FunctionMessage" | "FunctionMessageChunk" => "tool",
        _ => return None,
    })
}

/// A serialized LangChain message as a `{role, content, ...}` object: the
/// `dumpd` form (`{lc: 1, id: [..., "AIMessage"], kwargs}`) or
/// `messages_to_dict`'s `{type, data}`.
pub fn lc_message(message: &Value) -> Option<Value> {
    let msg = message.as_object()?;
    let kwargs = msg.get("kwargs").and_then(Value::as_object);
    let data = msg.get("data").and_then(Value::as_object);
    let (role, fields) =
        if let (Some(1.0), Some(kwargs)) = (msg.get("lc").and_then(Value::as_f64), kwargs) {
            let class = msg
                .get("id")
                .and_then(Value::as_array)
                .and_then(|ids| ids.last())
                .and_then(Value::as_str)
                .unwrap_or_default();
            let kind = kwargs
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (lc_role_by_class(class).or(lc_role_by_type(kind)), kwargs)
        } else if let (Some(data), Some(kind)) = (data, msg.get("type").and_then(Value::as_str)) {
            (lc_role_by_type(kind), data)
        } else {
            return None;
        };
    // `ChatMessage` carries its own role.
    let role = role
        .or(fields.get("role").and_then(Value::as_str))
        .unwrap_or("user");
    let mut out = Map::new();
    out.insert("role".to_string(), json!(role));
    out.insert(
        "content".to_string(),
        fields.get("content").cloned().unwrap_or_default(),
    );
    let additional = fields.get("additional_kwargs");
    // Older LangChain kept OpenAI's tool calls only in `additional_kwargs`.
    let tool_calls = fields
        .get("tool_calls")
        .filter(|calls| truthy(calls) && calls.is_array())
        .or(additional
            .and_then(|a| a.get("tool_calls"))
            .filter(|calls| truthy(calls) && calls.is_array()));
    if let Some(tool_calls) = tool_calls {
        out.insert("tool_calls".to_string(), tool_calls.clone());
    } else if let Some(function_call) = additional
        .and_then(|a| a.get("function_call"))
        .filter(|call| call.is_object())
    {
        out.insert("function_call".to_string(), function_call.clone());
    }
    if let Some(id) = fields.get("tool_call_id").filter(|id| !id.is_null()) {
        out.insert("tool_call_id".to_string(), id.clone());
    }
    Some(Value::Object(out))
}

fn as_messages(items: &[Value]) -> Vec<Value> {
    items
        .iter()
        .map(|item| lc_message(item).unwrap_or_else(|| item.clone()))
        .collect()
}

fn with_system(messages: Vec<Value>, system: Option<&Value>) -> Vec<Value> {
    match system {
        Some(system @ (Value::String(_) | Value::Array(_))) if truthy(system) => {
            let mut out = vec![json!({"role": "system", "content": system})];
            out.extend(messages);
            out
        }
        _ => messages,
    }
}

fn user(content: &Value) -> Value {
    json!({"role": "user", "content": content})
}

fn assistant(content: &Value) -> Value {
    json!({"role": "assistant", "content": content})
}

/// Splits an LLM run's inputs into (messages, tool definitions): LangChain
/// chat `{messages: [[...]]}` (first of the batch) and completion
/// `{prompts}`, wrapper kwargs `{messages, tools, ...}`, Responses
/// `{input, instructions}`, `{prompt}` or a string. None for anything else;
/// the caller keeps the raw inputs.
pub fn llm_input(inputs: &Value, invocation_params: &Value) -> Option<(Vec<Value>, Value)> {
    if let Value::String(text) = inputs {
        return (!text.is_empty()).then(|| (vec![user(inputs)], Value::Null));
    }
    let data = inputs.as_object()?;
    let params = invocation_params.as_object();
    let tools = [
        data.get("tools"),
        data.get("functions"),
        params.and_then(|p| p.get("tools")),
        params.and_then(|p| p.get("functions")),
    ]
    .into_iter()
    .flatten()
    .find(|tools| truthy(tools))
    .cloned()
    .unwrap_or_default();

    if let Some(messages) = data.get("messages").and_then(Value::as_array) {
        let messages = match messages.first() {
            Some(Value::Array(first)) if messages.iter().all(Value::is_array) => first,
            _ => messages,
        };
        return Some((
            with_system(as_messages(messages), data.get("system")),
            tools,
        ));
    }
    if let Some(prompt) = data
        .get("prompts")
        .and_then(Value::as_array)
        .and_then(|prompts| prompts.first())
        .filter(|prompt| prompt.is_string())
    {
        return Some((vec![user(prompt)], tools));
    }
    if let Some(input) = data.get("input") {
        let mut items = match input {
            Value::String(_) => vec![user(input)],
            Value::Array(items) => as_messages(items),
            _ => return None,
        };
        if let Some(instructions) = data
            .get("instructions")
            .filter(|i| truthy(i) && i.is_string())
        {
            items.insert(0, json!({"role": "system", "content": instructions}));
        }
        return Some((items, tools));
    }
    data.get("prompt")
        .filter(|prompt| prompt.is_string() && truthy(prompt))
        .map(|prompt| (vec![user(prompt)], tools))
}

/// An LLM run's outputs as a message list, before `normalize_messages`:
/// LangChain `generations`, OpenAI `choices`, a Responses API response, a
/// message object, `{messages}`, `{content}` or a string.
pub fn llm_output(outputs: &Value) -> Option<Vec<Value>> {
    if let Value::String(text) = outputs {
        return (!text.is_empty()).then(|| vec![assistant(outputs)]);
    }
    let data = outputs.as_object()?;
    if let Some(generations) = data.get("generations") {
        let first = generations.as_array().and_then(|g| g.first());
        let batch: Vec<&Value> = match first {
            Some(Value::Array(items)) => items.iter().collect(),
            Some(item) => vec![item],
            None => Vec::new(),
        };
        let messages: Vec<Value> = batch
            .into_iter()
            .filter_map(|generation| {
                lc_message(generation.get("message").unwrap_or(&Value::Null)).or_else(|| {
                    generation
                        .get("text")
                        .filter(|text| text.is_string())
                        .map(assistant)
                })
            })
            .collect();
        return (!messages.is_empty()).then_some(messages);
    }
    if let Some(choices) = data.get("choices").and_then(Value::as_array) {
        let messages: Vec<Value> = choices
            .iter()
            .filter_map(|choice| {
                choice
                    .get("message")
                    .filter(|message| message.is_object())
                    .cloned()
                    .or_else(|| {
                        choice
                            .get("text")
                            .filter(|text| text.is_string())
                            .map(assistant)
                    })
            })
            .collect();
        return (!messages.is_empty()).then_some(messages);
    }
    let output = data.get("output");
    if let Some(Value::Array(items)) = output
        && data.get("object").and_then(Value::as_str) == Some("response")
    {
        return Some(as_messages(items));
    }
    if data.contains_key("role")
        || (data.contains_key("content") && data.contains_key("tool_calls"))
    {
        return Some(vec![outputs.clone()]);
    }
    if let Some(listed) = data.get("messages").and_then(Value::as_array) {
        return Some(as_messages(listed));
    }
    if let Some(content @ (Value::String(_) | Value::Array(_))) = data.get("content") {
        return Some(vec![assistant(content)]);
    }
    if let Some(output) = output.filter(|o| o.is_string() && truthy(o)) {
        return Some(vec![assistant(output)]);
    }
    lc_message(output.unwrap_or(&Value::Null)).map(|message| vec![message])
}

/// Only a chain payload's known-small keys: LangGraph graphs and nodes pass
/// whole graph state around, repeated on every span.
fn small_state(payload: &Value) -> Map<String, Value> {
    let Some(payload) = payload.as_object() else {
        return Map::new();
    };
    let mut kept: Map<String, Value> = payload
        .iter()
        .filter(|(key, _)| SMALL_STATE_KEYS.contains(&key.as_str()))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    if let Some(prompt) = payload.get("prompt").and_then(Value::as_object) {
        let small_prompt: Map<String, Value> = prompt
            .iter()
            .filter(|(key, _)| SMALL_PROMPT_KEYS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        if !small_prompt.is_empty() {
            kept.insert("prompt".to_string(), Value::Object(small_prompt));
        }
    }
    kept
}

fn is_empty_payload(payload: &Value) -> bool {
    payload.is_null() || payload.as_object().is_some_and(Map::is_empty)
}

/// `gen_ai.input.messages` / `gen_ai.tool.definitions` for an LLM run with a
/// recognized shape, `lmnr.span.input` otherwise. Chain-like LangChain runs
/// keep only known-small keys.
pub fn input_attributes(
    run_type: &str,
    inputs: &Value,
    invocation_params: &Value,
    is_langchain: bool,
) -> Attributes {
    let mut out = Attributes::new();
    if is_empty_payload(inputs) {
        return out;
    }
    if is_llm(run_type)
        && let Some((messages, tools)) = llm_input(inputs, invocation_params)
    {
        out.insert(
            GEN_AI_INPUT_MESSAGES.to_string(),
            json_text(&Value::Array(normalize_messages(&messages, false))),
        );
        if truthy(&tools) {
            out.insert(GEN_AI_TOOL_DEFINITIONS.to_string(), json_text(&tools));
        }
        return out;
    }
    if is_chain_like(run_type, is_langchain) {
        let kept = small_state(inputs);
        if !kept.is_empty() {
            out.insert(SPAN_INPUT.to_string(), json_text(&Value::Object(kept)));
        }
        return out;
    }
    out.insert(SPAN_INPUT.to_string(), json_text(inputs));
    out
}

/// `gen_ai.output.messages` for an LLM run, `lmnr.span.output` otherwise.
pub fn output_attributes(run_type: &str, outputs: &Value, is_langchain: bool) -> Attributes {
    let mut out = Attributes::new();
    if is_empty_payload(outputs) {
        return out;
    }
    if is_llm(run_type)
        && let Some(messages) = llm_output(outputs)
    {
        out.insert(
            GEN_AI_OUTPUT_MESSAGES.to_string(),
            json_text(&Value::Array(normalize_messages(&messages, true))),
        );
        return out;
    }
    if is_chain_like(run_type, is_langchain) {
        let kept = small_state(outputs);
        if !kept.is_empty() {
            out.insert(SPAN_OUTPUT.to_string(), json_text(&Value::Object(kept)));
        }
        return out;
    }
    out.insert(SPAN_OUTPUT.to_string(), json_text(outputs));
    out
}

// --- model, provider, usage --------------------------------------------------

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

/// Every generation of a LangChain LLM result, across the batch.
fn generations(outputs: &Value) -> Vec<&Value> {
    outputs
        .get("generations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|batch| match batch {
            Value::Array(items) => items.iter().collect(),
            item => vec![item],
        })
        .filter(|generation| generation.is_object())
        .collect()
}

/// The fields of a generation's serialized AI message.
fn message_fields(generation: &Value) -> Option<&Value> {
    let message = generation.get("message")?;
    message
        .get("kwargs")
        .filter(|k| k.is_object())
        .or(message.get("data").filter(|d| d.is_object()))
}

/// LangSmith's `usage_metadata` (inclusive counts: input tokens include
/// cache reads and writes, output tokens include reasoning).
#[derive(Debug, Default, PartialEq)]
pub struct Usage {
    pub input_tokens: Option<f64>,
    pub output_tokens: Option<f64>,
    pub total_tokens: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_creation: Option<f64>,
    pub reasoning: Option<f64>,
    pub input_cost: Option<f64>,
    pub output_cost: Option<f64>,
    pub total_cost: Option<f64>,
}

impl Usage {
    fn from_metadata(usage: &Value) -> Self {
        Usage {
            input_tokens: number(usage.get("input_tokens")),
            output_tokens: number(usage.get("output_tokens")),
            total_tokens: number(usage.get("total_tokens")),
            cache_read: number(usage.pointer("/input_token_details/cache_read")),
            cache_creation: number(usage.pointer("/input_token_details/cache_creation")),
            reasoning: number(usage.pointer("/output_token_details/reasoning")),
            input_cost: number(usage.get("input_cost")),
            output_cost: number(usage.get("output_cost")),
            total_cost: number(usage.get("total_cost")),
        }
    }
}

fn add(total: Option<f64>, value: Option<&Value>) -> Option<f64> {
    match number(value) {
        Some(value) => Some(total.unwrap_or(0.0) + value),
        None => total,
    }
}

/// `usage_metadata` summed over every generation's AI message, as the
/// LangChain instrumentation sums it.
fn generations_usage(outputs: &Value) -> Option<Usage> {
    let usages: Vec<&Value> = generations(outputs)
        .into_iter()
        .filter_map(|generation| message_fields(generation)?.get("usage_metadata"))
        .filter(|usage| usage.is_object())
        .collect();
    if usages.is_empty() {
        return None;
    }
    let mut total = Usage::default();
    for usage in usages {
        total.input_tokens = add(total.input_tokens, usage.get("input_tokens"));
        total.output_tokens = add(total.output_tokens, usage.get("output_tokens"));
        total.cache_read = add(
            total.cache_read,
            usage.pointer("/input_token_details/cache_read"),
        );
        total.cache_creation = add(
            total.cache_creation,
            usage.pointer("/input_token_details/cache_creation"),
        );
        total.reasoning = add(
            total.reasoning,
            usage.pointer("/output_token_details/reasoning"),
        );
    }
    Some(total)
}

/// A provider's raw usage object, for runs whose outputs carry one but no
/// `usage_metadata`: OpenAI's `usage`, Anthropic's `usage` (input excludes
/// cache tokens), LangChain's `llm_output.token_usage`.
fn provider_usage(outputs: &Value) -> Option<Usage> {
    let usage = outputs.get("usage").filter(|u| u.is_object()).or(outputs
        .pointer("/llm_output/token_usage")
        .filter(|u| u.is_object()))?;
    if usage.get("prompt_tokens").is_some() || usage.get("completion_tokens").is_some() {
        return Some(Usage {
            input_tokens: number(usage.get("prompt_tokens")),
            output_tokens: number(usage.get("completion_tokens")),
            total_tokens: number(usage.get("total_tokens")),
            cache_read: number(usage.pointer("/prompt_tokens_details/cached_tokens")),
            reasoning: number(usage.pointer("/completion_tokens_details/reasoning_tokens")),
            ..Default::default()
        });
    }
    if usage.get("input_tokens").is_some() {
        let cache_read = number(usage.get("cache_read_input_tokens"));
        let cache_write = number(usage.get("cache_creation_input_tokens"));
        let input_tokens = number(usage.get("input_tokens"))
            .map(|tokens| tokens + cache_read.unwrap_or(0.0) + cache_write.unwrap_or(0.0));
        return Some(Usage {
            input_tokens,
            output_tokens: number(usage.get("output_tokens")),
            cache_read,
            cache_creation: cache_write,
            ..Default::default()
        });
    }
    None
}

/// The run's usage where LangSmith's backend looks for it: `usage_metadata`
/// in the outputs or the metadata, LangChain's AI messages, a provider's raw
/// usage.
pub fn usage(outputs: &Value, metadata: &Value) -> Option<Usage> {
    outputs
        .get("usage_metadata")
        .filter(|u| u.is_object())
        .or(metadata.get("usage_metadata").filter(|u| u.is_object()))
        .map(Usage::from_metadata)
        .or_else(|| generations_usage(outputs))
        .or_else(|| provider_usage(outputs))
}

/// Token counts and the costs a run reports itself.
pub fn usage_attributes(usage: &Usage) -> Attributes {
    let mut out = Attributes::new();
    let total_tokens = usage.total_tokens.or((usage.input_tokens.is_some()
        || usage.output_tokens.is_some())
    .then(|| usage.input_tokens.unwrap_or(0.0) + usage.output_tokens.unwrap_or(0.0)));
    for (key, value) in [
        (GEN_AI_USAGE_INPUT_TOKENS, usage.input_tokens),
        (GEN_AI_USAGE_OUTPUT_TOKENS, usage.output_tokens),
        (LLM_USAGE_TOTAL_TOKENS, total_tokens),
        (GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS, usage.cache_read),
        (GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS, usage.cache_creation),
        (GEN_AI_USAGE_REASONING_OUTPUT_TOKENS, usage.reasoning),
    ] {
        if let Some(value) = value {
            out.insert(key.to_string(), json!(value as i64));
        }
    }
    let total_cost = usage
        .total_cost
        .or((usage.input_cost.is_some() || usage.output_cost.is_some())
            .then(|| usage.input_cost.unwrap_or(0.0) + usage.output_cost.unwrap_or(0.0)));
    for (key, value) in [
        (GEN_AI_USAGE_INPUT_COST, usage.input_cost),
        (GEN_AI_USAGE_OUTPUT_COST, usage.output_cost),
        (GEN_AI_USAGE_COST, total_cost),
    ] {
        if let Some(value) = value {
            out.insert(key.to_string(), json!(value));
        }
    }
    out
}

/// LangChain's `ls_provider` as Laminar's model prices name the provider.
fn provider_name(metadata: &Value) -> Option<&str> {
    let provider = metadata
        .get("ls_provider")
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty())?;
    Some(match provider {
        "amazon_bedrock" => "bedrock",
        "google_vertexai" => "vertex_ai",
        "google_genai" => "gemini",
        other => other,
    })
}

fn first_str<'a>(values: impl IntoIterator<Item = Option<&'a Value>>) -> Option<&'a str> {
    values
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|value| !value.is_empty())
}

fn first_int<'a>(values: impl IntoIterator<Item = Option<&'a Value>>) -> Option<i64> {
    values.into_iter().flatten().find_map(Value::as_i64)
}

/// Reasoning / thinking request settings: OpenAI's effort, Anthropic's
/// `thinking` and `output_config.effort`, Gemini's `thinking_config` (or
/// LangChain's flat `thinking_budget` / `thinking_level`).
fn reasoning_attributes(params: &Value) -> Attributes {
    let thinking = params.get("thinking");
    let thinking_config = params.get("thinking_config");
    let mut out = Attributes::new();
    let strings = [
        (
            GEN_AI_REQUEST_REASONING_LEVEL,
            first_str([
                params.get("reasoning_effort"),
                params.pointer("/reasoning/effort"),
            ]),
        ),
        (
            GEN_AI_REQUEST_THINKING_TYPE,
            first_str([thinking.and_then(|t| t.get("type"))]),
        ),
        (
            GEN_AI_REQUEST_THINKING_LEVEL,
            first_str([
                thinking_config.and_then(|t| t.get("thinking_level")),
                params.get("thinking_level"),
            ]),
        ),
        (
            GEN_AI_REQUEST_EFFORT,
            first_str([params.pointer("/output_config/effort")]),
        ),
    ];
    for (key, value) in strings {
        if let Some(value) = value {
            out.insert(key.to_string(), json!(value));
        }
    }
    if let Some(budget) = first_int([
        thinking.and_then(|t| t.get("budget_tokens")),
        thinking_config.and_then(|t| t.get("thinking_budget")),
        params.get("thinking_budget"),
    ]) {
        out.insert(GEN_AI_REQUEST_THINKING_BUDGET.to_string(), json!(budget));
    }
    out
}

/// Model, provider and request parameters of an LLM run, from LangSmith's
/// `ls_*` metadata (what its own cost tracking reads), then the request.
pub fn request_attributes(
    inputs: &Value,
    metadata: &Value,
    invocation_params: &Value,
) -> Attributes {
    let mut out = Attributes::new();
    if let Some(model) = first_str([
        metadata.get("ls_model_name"),
        inputs.get("model"),
        invocation_params.get("model"),
        invocation_params.get("model_name"),
    ]) {
        out.insert(GEN_AI_REQUEST_MODEL.to_string(), json!(model));
    }
    if let Some(provider) = provider_name(metadata) {
        out.insert(GEN_AI_SYSTEM.to_string(), json!(provider));
    }
    // The request's own parameters: LangChain's invocation params, or the
    // kwargs a wrapper recorded as inputs.
    let params = Some(invocation_params)
        .filter(|params| truthy(params) && params.is_object())
        .unwrap_or(inputs);
    if let Some(map) = params.as_object() {
        out.extend(model_parameter_attributes(map));
    }
    out.extend(reasoning_attributes(params));
    for (key, attribute) in [
        ("ls_temperature", GEN_AI_REQUEST_TEMPERATURE),
        ("ls_max_tokens", GEN_AI_REQUEST_MAX_TOKENS),
    ] {
        if let Some(value) = metadata.get(key).filter(|v| v.is_number())
            && !out.contains_key(attribute)
        {
            out.insert(attribute.to_string(), value.clone());
        }
    }
    if let Some(stop) = metadata
        .get("ls_stop")
        .and_then(Value::as_array)
        .filter(|stop| !stop.is_empty() && stop.iter().all(Value::is_string))
        && !out.contains_key(GEN_AI_REQUEST_STOP_SEQUENCES)
    {
        out.insert(
            GEN_AI_REQUEST_STOP_SEQUENCES.to_string(),
            Value::Array(stop.clone()),
        );
    }
    out
}

/// Provider finish reasons as the GenAI semconv names them.
fn finish_reason(value: &Value) -> Option<String> {
    let reason = value.as_str().filter(|r| !r.is_empty())?;
    Some(
        match reason {
            "tool_calls" | "function_call" | "tool_use" => "tool_call",
            "end_turn" | "stop_sequence" => "stop",
            "max_tokens" => "length",
            other => other,
        }
        .to_string(),
    )
}

/// Each generation's (LangChain) or choice's (OpenAI) finish reason, or a
/// message's `stop_reason` (Anthropic), deduplicated.
fn finish_reasons(outputs: &Value) -> Vec<String> {
    let mut raw: Vec<&Value> = Vec::new();
    for generation in generations(outputs) {
        let info = generation.get("generation_info");
        let reason = info
            .and_then(|i| i.get("finish_reason"))
            .filter(|r| truthy(r))
            .or(info.and_then(|i| i.get("stop_reason")));
        raw.extend(reason);
    }
    for choice in outputs
        .get("choices")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        raw.extend(choice.get("finish_reason"));
    }
    raw.extend(outputs.get("stop_reason"));
    let mut out: Vec<String> = Vec::new();
    for reason in raw.into_iter().filter_map(finish_reason) {
        if !out.contains(&reason) {
            out.push(reason);
        }
    }
    out
}

/// Response model, id and finish reasons: OpenAI / Anthropic response
/// fields, or the `response_metadata` on LangChain's AI message.
pub fn response_attributes(outputs: &Value) -> Attributes {
    let mut model = outputs.get("model");
    let mut response_id = outputs.get("id");
    if let Some(generation) = generations(outputs).first() {
        let response_metadata = message_fields(generation).and_then(|f| f.get("response_metadata"));
        model = response_metadata
            .and_then(|m| m.get("model_name"))
            .filter(|m| truthy(m))
            .or(response_metadata.and_then(|m| m.get("model")));
        response_id = response_metadata.and_then(|m| m.get("id"));
        if !model.is_some_and(truthy) {
            model = outputs.pointer("/llm_output/model_name");
        }
    }
    let mut out = Attributes::new();
    if let Some(model) = first_str([model]) {
        out.insert(GEN_AI_RESPONSE_MODEL.to_string(), json!(model));
    }
    if let Some(id) = first_str([response_id]) {
        out.insert(GEN_AI_RESPONSE_ID.to_string(), json!(id));
    }
    let reasons = finish_reasons(outputs);
    if !reasons.is_empty() {
        out.insert(GEN_AI_RESPONSE_FINISH_REASONS.to_string(), json!(reasons));
    }
    out
}

// --- session, user, tags -------------------------------------------------------

/// A metadata value as an id: non-empty strings and numbers.
fn metadata_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// LangChain's step tags (`seq:step:N`, `graph:step:N`, `map:key:*`) and
/// LangSmith's `langsmith:*` markers.
fn is_internal_tag(tag: &str) -> bool {
    let numbered = |prefix: &str| {
        tag.strip_prefix(prefix)
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    numbered("seq:step:")
        || numbered("graph:step:")
        || tag.starts_with("map:key:")
        || tag.starts_with("langsmith:")
}

/// Session, user and tags, read as the LangChain instrumentation reads them.
/// Run metadata itself is not recorded: LangChain and LangGraph fill it with
/// their own keys.
pub fn association_attributes(metadata: &Value, tags: &Value) -> Attributes {
    let mut out = Attributes::new();
    if let Some(session) = SESSION_METADATA_KEYS
        .iter()
        .find_map(|key| metadata_text(metadata.get(*key)))
    {
        out.insert(ASSOCIATION_SESSION_ID.to_string(), json!(session));
    }
    if let Some(user) = metadata_text(metadata.get("user_id")) {
        out.insert(ASSOCIATION_USER_ID.to_string(), json!(user));
    }
    let mut kept: Vec<&str> = Vec::new();
    for tag in tags
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !is_internal_tag(tag) && !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    if !kept.is_empty() {
        out.insert(ASSOCIATION_TAGS.to_string(), json!(kept));
    }
    out
}

// --- agents and tools ----------------------------------------------------------

/// A chain-like LangChain run's GenAI operation: the root of a LangChain run
/// tree invokes an agent, nested ones execute a task.
pub fn agent_attributes(
    run_type: &str,
    name: &str,
    run_id: &str,
    is_langchain: bool,
    is_root: bool,
) -> Attributes {
    let mut out = Attributes::new();
    if !is_chain_like(run_type, is_langchain) {
        return out;
    }
    if !is_root {
        out.insert("gen_ai.operation.name".to_string(), json!("execute_task"));
        return out;
    }
    out.insert("gen_ai.operation.name".to_string(), json!("invoke_agent"));
    out.insert("gen_ai.agent.name".to_string(), json!(name));
    out.insert("gen_ai.agent.id".to_string(), json!(run_id));
    out
}

/// A tool run's identity: the tool name, and the id of the model's tool call
/// it answers (LangChain's `extra.tool_call_id`), which consumers use to
/// match TOOL spans to the LLM's `tool_call` parts.
pub fn tool_attributes(run_type: &str, name: &str, extra: &Value) -> Attributes {
    let mut out = Attributes::new();
    if !is_tool(run_type) {
        return out;
    }
    out.insert("gen_ai.operation.name".to_string(), json!("execute_tool"));
    out.insert("gen_ai.tool.name".to_string(), json!(name));
    out.insert("gen_ai.tool.type".to_string(), json!("function"));
    if let Some(id) = first_str([extra.get("tool_call_id")]) {
        out.insert("gen_ai.tool.call.id".to_string(), json!(id));
    }
    out
}

// --- errors ----------------------------------------------------------------------

fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '.')
}

/// An `exception` event's attributes from LangSmith's error string:
/// `repr(exc)`, a blank line, then the traceback (Python), or the message
/// (JS).
pub fn exception_attributes(error: &str) -> Attributes {
    let (head, stacktrace) = error.split_once("\n\n").unwrap_or((error, ""));
    let head = head.trim();
    let mut exception_type = "Error";
    let mut message = head.to_string();
    // `ValueError('bad')`
    let repr = head
        .strip_suffix(')')
        .and_then(|rest| rest.split_once('('))
        .filter(|(name, _)| is_identifier(name));
    if let Some((name, inner)) = repr {
        exception_type = name;
        let inner = inner.trim();
        let quoted = inner.len() >= 2
            && (inner.starts_with('\'') || inner.starts_with('"'))
            && inner.ends_with(&inner[..1]);
        message = if quoted {
            inner[1..inner.len() - 1].to_string()
        } else {
            inner.to_string()
        };
    } else if let Some((name, rest)) = head.split_once(':')
        && is_identifier(name)
    {
        // `TypeError: bad`
        exception_type = name;
        message = rest.trim().to_string();
    }
    let mut out = Attributes::new();
    out.insert("exception.type".to_string(), json!(exception_type));
    out.insert("exception.message".to_string(), json!(message));
    if !stacktrace.trim().is_empty() {
        out.insert("exception.stacktrace".to_string(), json!(stacktrace.trim()));
    }
    out
}

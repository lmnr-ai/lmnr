//! LLM input / output messages in Laminar's shape, for every import source.
//! A port of the Python SDK's `bridges/shared/messages.py`, so an imported
//! trace and the same trace recorded live through a bridge store the same
//! messages; keep the two in step.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

const TEXT_PART_TYPES: [&str; 3] = ["text", "input_text", "output_text"];
/// Responses API items that hold an assistant tool call, and their results.
const RESPONSES_CALL_TYPES: [&str; 2] = ["function_call", "custom_tool_call"];
const RESPONSES_CALL_OUTPUT_TYPES: [&str; 2] = ["function_call_output", "custom_tool_call_output"];

/// Brings LLM input / output messages to Laminar's shape: `{role, content}`,
/// where content is a string or a list of `text`, `reasoning` and
/// `tool_call` (`{id, name, arguments}`) parts, and a tool result is
/// `{role: "tool", content, tool_call_id}`.
///
/// Covers OpenAI chat (`tool_calls`), Responses API items, LangChain
/// (`args`), Anthropic (`tool_use`, `tool_result`, `thinking`), Gemini's
/// `model` role and openinference's `message_content` wrappers. Inputs and
/// outputs go through the same rules, so an assistant turn is identical in
/// the call that produced it and in the next call's history (ingestion
/// dedups messages by hash). Consecutive Responses API items of one
/// assistant turn are merged into one assistant message.
pub fn normalize_messages(messages: &[Value], is_output: bool) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    // Index in `out` of the open Responses assistant turn
    let mut turn: Option<usize> = None;
    let mut turns: Vec<usize> = Vec::new();

    for item in messages {
        let Some(it) = item.as_object() else {
            out.push(item.clone());
            turn = None;
            continue;
        };
        let kind = it.get("type").and_then(Value::as_str);
        if !it.contains_key("role")
            && kind.is_some_and(|kind| {
                RESPONSES_CALL_TYPES.contains(&kind)
                    || kind == "reasoning"
                    || kind.ends_with("_call")
            })
        {
            let index = open_turn(&mut out, &mut turn, &mut turns);
            extend_turn(&mut out[index], normalize_part(item));
            continue;
        }
        if kind.is_some_and(|kind| RESPONSES_CALL_OUTPUT_TYPES.contains(&kind)) {
            out.push(json!({
                "role": "tool",
                "content": normalize_content(&field(it, "output")),
                "tool_call_id": field(it, "call_id"),
            }));
            turn = None;
            continue;
        }
        if it.contains_key("role")
            || (is_output && (it.contains_key("content") || it.contains_key("tool_calls")))
        {
            let mut normalized = normalize_message(it, is_output);
            let merges = normalized.len() == 1
                && normalized[0].get("role").and_then(Value::as_str) == Some("assistant")
                && (turn.is_some() || kind == Some("message"));
            if merges {
                let content = normalized
                    .pop()
                    .map(|mut message| message["content"].take());
                let parts = match content {
                    Some(Value::Array(parts)) => parts,
                    Some(Value::Null) | None => Vec::new(),
                    Some(other) => normalize_part(&other),
                };
                let index = open_turn(&mut out, &mut turn, &mut turns);
                extend_turn(&mut out[index], parts);
                continue;
            }
            out.extend(normalized);
            turn = None;
            continue;
        }
        out.push(item.clone());
        turn = None;
    }

    for index in turns {
        if let Value::Array(parts) = out[index]["content"].take() {
            out[index]["content"] = collapse(dedupe_tool_calls(parts));
        }
    }
    out
}

/// A string, or a list of content parts, in Laminar's shape.
pub fn normalize_content(content: &Value) -> Value {
    match content {
        Value::Array(parts) => collapse(dedupe_tool_calls(
            parts.iter().flat_map(normalize_part).collect(),
        )),
        other => other.clone(),
    }
}

fn open_turn(out: &mut Vec<Value>, turn: &mut Option<usize>, turns: &mut Vec<usize>) -> usize {
    *turn.get_or_insert_with(|| {
        out.push(json!({"role": "assistant", "content": []}));
        turns.push(out.len() - 1);
        out.len() - 1
    })
}

fn extend_turn(message: &mut Value, parts: Vec<Value>) {
    if let Some(content) = message["content"].as_array_mut() {
        content.extend(parts);
    }
}

/// `map[key]`, null when missing, as Python's `dict.get`.
fn field(map: &Map<String, Value>, key: &str) -> Value {
    map.get(key).cloned().unwrap_or(Value::Null)
}

fn tool_call_part(id: Value, name: Value, arguments: Value) -> Value {
    json!({"type": "tool_call", "id": id, "name": name, "arguments": arguments})
}

/// Summary (else raw reasoning) text of a Responses API reasoning item.
fn reasoning_text(item: &Map<String, Value>) -> String {
    for key in ["summary", "content"] {
        if let Some(blocks) = item.get(key).and_then(Value::as_array) {
            let texts: Vec<&str> = blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            if !texts.is_empty() {
                return texts.join("\n\n");
            }
        }
    }
    String::new()
}

/// One content part in Laminar's shape (`text`, `reasoning`, `tool_call`);
/// an empty list drops it. Unknown parts are kept as they are.
fn normalize_part(part: &Value) -> Vec<Value> {
    let p = match part {
        Value::String(text) => return vec![json!({"type": "text", "text": text})],
        Value::Object(p) => p,
        other => return vec![other.clone()],
    };
    let kind = p.get("type").and_then(Value::as_str);
    match kind {
        Some(kind)
            if TEXT_PART_TYPES.contains(&kind) && p.get("text").is_some_and(Value::is_string) =>
        {
            return vec![json!({"type": "text", "text": p["text"]})];
        }
        Some("tool_call") => {
            // LangChain names the arguments `args`.
            let args = p
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| field(p, "args"));
            return vec![tool_call_part(field(p, "id"), field(p, "name"), args)];
        }
        Some("tool_use") => {
            return vec![tool_call_part(
                field(p, "id"),
                field(p, "name"),
                field(p, "input"),
            )];
        }
        Some(kind) if RESPONSES_CALL_TYPES.contains(&kind) => {
            let args = p
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| field(p, "input"));
            let id = Some(field(p, "call_id"))
                .filter(truthy)
                .unwrap_or_else(|| field(p, "id"));
            return vec![tool_call_part(id, field(p, "name"), args)];
        }
        Some(kind @ ("reasoning" | "thinking")) => {
            let key = if kind == "reasoning" {
                "text"
            } else {
                "thinking"
            };
            let text = match p.get(key).and_then(Value::as_str) {
                Some(text) => text.to_string(),
                None => reasoning_text(p),
            };
            return if text.is_empty() {
                Vec::new()
            } else {
                vec![json!({"type": "reasoning", "text": text})]
            };
        }
        Some("redacted_thinking") => return Vec::new(),
        _ => {}
    }
    // openinference message contents: `{message_content: {type, text}}`, and
    // `{message_content: {type: "tool_use"}, tool_call: {...}}` for Anthropic.
    let untyped = p.get("type").is_none_or(Value::is_null);
    if let (true, Some(content)) = (untyped, p.get("message_content").and_then(Value::as_object)) {
        if let Some(tool_call) = p.get("tool_call").and_then(Value::as_object) {
            let function = tool_call
                .get("function")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            return vec![tool_call_part(
                field(tool_call, "id"),
                field(&function, "name"),
                field(&function, "arguments"),
            )];
        }
        if content.get("type").and_then(Value::as_str) == Some("tool_use") {
            return Vec::new();
        }
        return normalize_part(&Value::Object(content.clone()));
    }
    vec![part.clone()]
}

/// Drops repeated tool calls (same id) within one message: LangChain keeps a
/// call both in the content blocks and in `tool_calls`.
fn dedupe_tool_calls(parts: Vec<Value>) -> Vec<Value> {
    let mut seen: HashSet<String> = HashSet::new();
    parts
        .into_iter()
        .filter(|part| {
            if part.get("type").and_then(Value::as_str) != Some("tool_call") {
                return true;
            }
            match part.get("id").and_then(Value::as_str) {
                Some(id) if !id.is_empty() => seen.insert(id.to_string()),
                _ => true,
            }
        })
        .collect()
}

/// Content parts as message content. A single text part becomes a string, so
/// `"hi"` and `[{"type": "text", "text": "hi"}]` hash the same.
fn collapse(mut parts: Vec<Value>) -> Value {
    if let [Value::Object(only)] = parts.as_slice()
        && only.get("type").and_then(Value::as_str) == Some("text")
        && only.len() == 2
        && only.contains_key("text")
    {
        return parts
            .pop()
            .map(|mut part| part["text"].take())
            .unwrap_or_default();
    }
    Value::Array(parts)
}

/// A chat message as `{role, content, tool_call_id?, name?}`; provider extras
/// are dropped so a turn's output equals its copy in the next call's history.
/// Anthropic `tool_result` parts become `tool` messages.
fn normalize_message(msg: &Map<String, Value>, is_output: bool) -> Vec<Value> {
    let mut role = field(msg, "role");
    if role.as_str() == Some("model") || (role.is_null() && is_output) {
        role = json!("assistant");
    }
    let content = field(msg, "content");
    let mut parts: Option<Vec<Value>> = content
        .as_array()
        .map(|items| items.iter().flat_map(normalize_part).collect());

    let mut calls: Vec<Value> = Vec::new();
    if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
        for tc in tool_calls {
            match tc.as_object() {
                Some(call) if call.get("function").is_some_and(Value::is_object) => {
                    let function = &call["function"];
                    calls.push(tool_call_part(
                        field(call, "id"),
                        function.get("name").cloned().unwrap_or_default(),
                        function.get("arguments").cloned().unwrap_or_default(),
                    ));
                }
                // LangChain `{id, name, args}`.
                Some(call) if !call.contains_key("type") && call.contains_key("name") => {
                    let mut typed = call.clone();
                    typed.insert("type".to_string(), json!("tool_call"));
                    calls.extend(normalize_part(&Value::Object(typed)));
                }
                _ => calls.extend(normalize_part(tc)),
            }
        }
    }
    if let Some(function_call) = msg.get("function_call").and_then(Value::as_object) {
        calls.push(tool_call_part(
            Value::Null,
            field(function_call, "name"),
            field(function_call, "arguments"),
        ));
    }
    if !calls.is_empty() {
        let parts = parts.get_or_insert_with(|| match content.as_str() {
            Some(text) if !text.is_empty() => vec![json!({"type": "text", "text": text})],
            _ => Vec::new(),
        });
        parts.extend(calls);
    }

    let mut results: Vec<Value> = Vec::new();
    if let Some(all) = parts.take_if(|_| role.as_str() == Some("user")) {
        let mut rest = Vec::new();
        for part in all {
            match part.as_object() {
                Some(p) if p.get("type").and_then(Value::as_str) == Some("tool_result") => {
                    results.push(json!({
                        "role": "tool",
                        "content": normalize_content(&field(p, "content")),
                        "tool_call_id": field(p, "tool_use_id"),
                    }));
                }
                _ => rest.push(part),
            }
        }
        if !results.is_empty() && rest.is_empty() {
            return results;
        }
        parts = Some(rest);
    }

    let mut out = Map::new();
    out.insert("role".to_string(), role);
    out.insert(
        "content".to_string(),
        match parts {
            Some(parts) => collapse(dedupe_tool_calls(parts)),
            None => content,
        },
    );
    for key in ["tool_call_id", "name"] {
        if let Some(value) = msg.get(key).filter(|value| !value.is_null()) {
            out.insert(key.to_string(), value.clone());
        }
    }
    results.push(Value::Object(out));
    results
}

/// Python's truthiness, for the `a or b` fallbacks the ported rules use.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_call_turns_match_in_output_and_next_input() {
        let output = normalize_messages(
            &[json!({
                "role": "assistant",
                "content": "",
                "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "get", "arguments": "{}"}}],
                "refusal": null
            })],
            true,
        );
        let next_input = normalize_messages(
            &[
                json!({"role": "user", "content": "hi"}),
                json!({
                    "role": "assistant",
                    "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "get", "arguments": "{}"}}]
                }),
                json!({"role": "tool", "content": "42", "tool_call_id": "c1"}),
            ],
            false,
        );
        assert_eq!(
            output,
            vec![json!({
                "role": "assistant",
                "content": [{"type": "tool_call", "id": "c1", "name": "get", "arguments": "{}"}]
            })]
        );
        assert_eq!(next_input[1], output[0]);
        assert_eq!(
            next_input[2],
            json!({"role": "tool", "content": "42", "tool_call_id": "c1"})
        );
    }

    #[test]
    fn anthropic_blocks() {
        let messages = normalize_messages(
            &[
                json!({"role": "assistant", "content": [
                    {"type": "thinking", "thinking": "hmm", "signature": "x"},
                    {"type": "text", "text": "let me check"},
                    {"type": "tool_use", "id": "t1", "name": "search", "input": {"q": "a"}}
                ]}),
                json!({"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "found"}]}
                ]}),
            ],
            false,
        );
        assert_eq!(
            messages,
            vec![
                json!({"role": "assistant", "content": [
                    {"type": "reasoning", "text": "hmm"},
                    {"type": "text", "text": "let me check"},
                    {"type": "tool_call", "id": "t1", "name": "search", "arguments": {"q": "a"}}
                ]}),
                json!({"role": "tool", "content": "found", "tool_call_id": "t1"}),
            ]
        );
    }

    #[test]
    fn langchain_tool_calls_are_deduplicated() {
        let messages = normalize_messages(
            &[json!({
                "role": "assistant",
                "content": [{"type": "tool_use", "id": "t1", "name": "f", "input": {}}],
                "tool_calls": [{"id": "t1", "name": "f", "args": {}}]
            })],
            true,
        );
        assert_eq!(
            messages,
            vec![json!({"role": "assistant", "content": [
                {"type": "tool_call", "id": "t1", "name": "f", "arguments": {}}
            ]})]
        );
    }

    #[test]
    fn responses_items_merge_into_one_turn() {
        let messages = normalize_messages(
            &[
                json!({"role": "user", "content": "hi"}),
                json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": "think"}]}),
                json!({"type": "function_call", "call_id": "c1", "name": "f", "arguments": "{}"}),
                json!({"type": "function_call_output", "call_id": "c1", "output": "ok"}),
                json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "done"}]}),
            ],
            false,
        );
        assert_eq!(
            messages,
            vec![
                json!({"role": "user", "content": "hi"}),
                json!({"role": "assistant", "content": [
                    {"type": "reasoning", "text": "think"},
                    {"type": "tool_call", "id": "c1", "name": "f", "arguments": "{}"}
                ]}),
                json!({"role": "tool", "content": "ok", "tool_call_id": "c1"}),
                json!({"role": "assistant", "content": "done"}),
            ]
        );
    }
}

//! ATIF steps as chat messages in the shape every import source stores
//! (`trace_imports::messages`): `{role, content}` with `text`, `reasoning` and
//! `tool_call` parts, and tool results as `{role: "tool", content,
//! tool_call_id}`. An agent step builds the same message as its call's output
//! and as later calls' history, so ingestion stores the turn once.

use serde_json::{Value, json};

use super::reader::{self, Extension, ORDERED_CONTENT};

/// A string, or content parts. Media is stored beside the trajectory file, which
/// we never receive: only a URL is kept as an image, a path becomes a mention.
pub fn content(value: Option<&Value>) -> Value {
    match value {
        None | Some(Value::Null) => json!(""),
        Some(Value::Array(parts)) => collapse(parts.iter().map(content_part).collect()),
        Some(other) => other.clone(),
    }
}

fn content_part(part: &Value) -> Value {
    let kind = reader::text(part, "type").unwrap_or("attachment");
    if kind == "text" {
        return json!({"type": "text", "text": reader::text(part, "text").unwrap_or_default()});
    }
    let Some(source) = part.get("source") else {
        return part.clone();
    };
    let path = reader::text(source, "path").unwrap_or_default();
    let is_url = ["https://", "http://", "data:"]
        .iter()
        .any(|scheme| path.starts_with(scheme));
    if kind == "image" && is_url {
        return json!({"type": "image_url", "image_url": {"url": path}});
    }
    json!({"type": "text", "text": format!("[{kind}: {path}]")})
}

/// A lone text part is its string, as `normalize_messages` stores it.
fn collapse(mut parts: Vec<Value>) -> Value {
    if let [part] = parts.as_mut_slice()
        && reader::text(part, "type") == Some("text")
    {
        return part["text"].take();
    }
    Value::Array(parts)
}

/// The content as plain text, for tool outputs and previews.
pub fn content_text(value: Option<&Value>) -> String {
    match content(value) {
        Value::String(text) => text,
        Value::Array(parts) => parts
            .iter()
            .map(|part| match reader::text(part, "text") {
                Some(text) => text.to_string(),
                None => match part.pointer("/image_url/url").and_then(Value::as_str) {
                    Some(url) if !url.starts_with("data:") => format!("[image: {url}]"),
                    _ => format!("[{}]", reader::text(part, "type").unwrap_or("attachment")),
                },
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// The arguments as the model produced them: lmnr-atif `raw_arguments` when
/// they weren't a JSON object.
pub fn arguments(tool_call: &Value, ext: Option<&Extension>) -> Value {
    reader::fields(tool_call, ext)
        .get("raw_arguments")
        .filter(|raw| raw.is_string())
        .or_else(|| tool_call.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// An assistant turn: an agent step (`message`) or an `LmnrMessage`
/// (`content`), which share the other fields.
fn assistant(turn: &Value, content_key: &str, ext: Option<&Extension>) -> Value {
    let mut parts = Vec::new();
    let mut tool_calls: Vec<&Value> = reader::list(turn, "tool_calls").iter().collect();
    let tool_call_part = |tool_call: &Value| {
        json!({
            "type": "tool_call",
            "id": tool_call.get("tool_call_id"),
            "name": tool_call.get("function_name"),
            "arguments": arguments(tool_call, ext),
        })
    };
    let ordered = reader::list(turn, ORDERED_CONTENT);
    for part in ordered {
        match reader::text(part, "type") {
            Some("reasoning") => parts.push(part.clone()),
            Some("tool_call") => {
                let id = part.get("tool_call_id");
                let position = tool_calls.iter().position(|c| c.get("tool_call_id") == id);
                parts.extend(position.map(|index| tool_call_part(tool_calls.remove(index))));
            }
            _ => parts.push(content_part(part)),
        }
    }
    if ordered.is_empty() {
        if let Some(reasoning) = reader::text(turn, "reasoning_content") {
            parts.push(json!({"type": "reasoning", "text": reasoning}));
        }
        match content(turn.get(content_key)) {
            Value::Array(items) => parts.extend(items),
            Value::String(text) if text.is_empty() => {}
            Value::String(text) => parts.push(json!({"type": "text", "text": text})),
            other => parts.push(json!({"type": "text", "text": other.to_string()})),
        }
    }
    parts.extend(tool_calls.into_iter().map(tool_call_part));
    let content = if parts.is_empty() {
        json!("")
    } else {
        collapse(parts)
    };
    json!({"role": "assistant", "content": content})
}

pub fn assistant_message(step: &Value, ext: Option<&Extension>) -> Value {
    assistant(step, "message", ext)
}

/// An `LmnrMessage` (§3) of an `input_messages` override.
pub fn lmnr_message(message: &Value, ext: Option<&Extension>) -> Value {
    match reader::text(message, "role").unwrap_or("user") {
        "assistant" => assistant(message, "content", ext),
        role => {
            let mut out = json!({"role": role, "content": content(message.get("content"))});
            if let Some(id) = reader::text(message, "tool_call_id") {
                out["tool_call_id"] = json!(id);
            }
            out
        }
    }
}

pub fn system_message(step: &Value, ext: Option<&Extension>) -> Value {
    let role = reader::text(reader::fields(step, ext), "role").unwrap_or("system");
    json!({"role": role, "content": content(step.get("message"))})
}

/// What the agent read after the step: tool results, or feedback without a
/// call.
pub fn observation_messages(step: &Value) -> Vec<Value> {
    reader::results(step)
        .iter()
        .map(|result| {
            let content = content(result.get("content"));
            match reader::text(result, "source_call_id") {
                Some(id) => json!({"role": "tool", "content": content, "tool_call_id": id}),
                None => json!({"role": "user", "content": content}),
            }
        })
        .collect()
}

/// Messages a step adds to the conversation (§6.4).
pub fn step_messages(step: &Value, ext: Option<&Extension>) -> Vec<Value> {
    let mut messages = match reader::source(step) {
        "agent" => {
            if is_synthetic(step, ext) {
                return Vec::new();
            }
            let mut messages = vec![assistant_message(step, ext)];
            messages.extend(observation_messages(step));
            return messages;
        }
        // Only marks that the context changed.
        "system"
            if step.pointer("/extra/context_management").is_some()
                && content_text(step.get("message")).is_empty() =>
        {
            Vec::new()
        }
        "system" => vec![system_message(step, ext)],
        _ => vec![json!({"role": "user", "content": content(step.get("message"))})],
    };
    // Content injected by a system or user step; a result that only names a
    // subagent has none.
    messages.extend(
        observation_messages(step)
            .into_iter()
            .filter(|message| message["content"] != json!("")),
    );
    messages
}

/// Made up by the writer to carry tool calls no LLM call issued, so the model
/// never saw it (§6.5).
fn is_synthetic(step: &Value, ext: Option<&Extension>) -> bool {
    reader::fields(step, ext).get("synthetic") == Some(&Value::Bool(true))
}

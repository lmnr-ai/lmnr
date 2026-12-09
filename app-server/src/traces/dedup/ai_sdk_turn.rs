//! Vercel AI SDK (v5+) assistant turns in the shape the SDK re-sends them.
//!
//! An LLM span's output is the step's content parts as returned; the next
//! step's prompt is built from them by `toResponseMessages` and
//! `convertToLanguageModelPrompt`, which keep a fixed set of fields per part
//! type, rename `providerMetadata` to `providerOptions`, re-encode files and
//! provider-run tool results, and drop sources and empty text. Rewriting both
//! sides to the prompt shape lets a turn and its copy in the next input hash
//! the same. lmnr-ts records outputs in this shape already
//! (`buildLlmOutputMessages`); this covers SDKs that record the parts as
//! returned. Keep the two in step.

use serde_json::{Map, Value, json};

fn part_type(part: &Map<String, Value>) -> &str {
    part.get("type").and_then(Value::as_str).unwrap_or_default()
}

/// An assistant message with a part only the AI SDK emits. A plain-text turn
/// has nothing to rewrite.
pub(super) fn is_ai_sdk_assistant(message: &Map<String, Value>) -> bool {
    message.get("role").and_then(Value::as_str) == Some("assistant")
        && message
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|parts| {
                parts.iter().filter_map(Value::as_object).any(|part| {
                    part.contains_key("providerMetadata")
                        || part.contains_key("providerOptions")
                        || match part_type(part) {
                            "tool-call"
                            | "tool-error"
                            | "source"
                            | "custom"
                            | "reasoning-file"
                            | "tool-approval-request" => true,
                            "reasoning" => part.contains_key("text"),
                            "file" => part.get("file").is_some_and(Value::is_object),
                            "tool-result" => part.contains_key("toolCallId"),
                            _ => false,
                        }
                })
            })
}

/// Whether [`normalize`] would change an [`is_ai_sdk_assistant`] message's
/// parts. Key order is ignored, as by the content hash.
pub(super) fn needs_normalizing(parts: &[Value]) -> bool {
    parts.iter().any(|part| match part {
        Value::Object(part) => prompt_part(part.clone()).as_ref() != Some(part),
        _ => false,
    })
}

/// Rewrites the parts of an [`is_ai_sdk_assistant`] message to the prompt shape.
pub(super) fn normalize(parts: &mut Vec<Value>) {
    *parts = std::mem::take(parts)
        .into_iter()
        .filter_map(|part| match part {
            Value::Object(part) => prompt_part(part).map(Value::Object),
            other => Some(other),
        })
        .collect();
}

/// Fields of a v5+ response part the prompt never re-sends: tool-call display
/// and parse-failure fields from `parseToolCall`, and text citations. A
/// denylist, not the prompt's allowlist, so parts the SDK never reshapes
/// (v4 `args`, a reasoning `signature`) pass through whole.
const RESPONSE_ONLY_KEYS: [&str; 6] = [
    "title",
    "toolMetadata",
    "dynamic",
    "invalid",
    "error",
    "citations",
];

/// The part as the next prompt carries it; `None` when the prompt leaves it
/// out.
fn prompt_part(mut part: Map<String, Value>) -> Option<Map<String, Value>> {
    if let Some(metadata) = part.shift_remove("providerMetadata")
        && !part.contains_key("providerOptions")
    {
        part.insert("providerOptions".to_string(), metadata);
    }
    let kind = part_type(&part).to_string();
    match kind.as_str() {
        "source" | "tool-approval-request" => None,
        "text"
            if part.get("text").and_then(Value::as_str) == Some("")
                && !part.contains_key("providerOptions") =>
        {
            None
        }
        "text" | "reasoning" | "custom" | "tool-call" => {
            // `typeof` is `"object"` for `null` and arrays too, so those stay.
            if kind == "tool-call"
                && part.get("invalid") == Some(&Value::Bool(true))
                && !matches!(
                    part.get("input"),
                    Some(Value::Object(_) | Value::Array(_) | Value::Null)
                )
            {
                part.insert("input".to_string(), json!({}));
            }
            for key in RESPONSE_ONLY_KEYS {
                part.shift_remove(key);
            }
            Some(part)
        }
        // A serialized `GeneratedFile`, re-sent as base64 inline data. One
        // holding raw bytes has no `base64Data` and stays as is.
        "file" | "reasoning-file" => {
            let Some(Value::Object(file)) = part.get("file") else {
                return Some(part);
            };
            let Some(data) = file.get("base64Data").filter(|d| d.is_string()).cloned() else {
                return Some(part);
            };
            let media_type = file.get("mediaType").cloned().unwrap_or(Value::Null);
            part.insert("data".to_string(), json!({"type": "data", "data": data}));
            part.insert("mediaType".to_string(), media_type);
            Some(pick(
                part,
                &["type", "data", "mediaType", "providerOptions"],
            ))
        }
        // Response-shaped results (the call's `input` next to the raw output)
        // stay in the turn only when the provider ran the tool. A tool's own
        // `toModelOutput` is not applied.
        "tool-error" | "tool-result" if kind == "tool-error" || part.contains_key("input") => {
            if part.get("providerExecuted") != Some(&Value::Bool(true)) {
                return None;
            }
            let output = if kind == "tool-error" {
                json!({"type": "error-json", "value": part.shift_remove("error").unwrap_or(Value::Null)})
            } else {
                match part.shift_remove("output") {
                    Some(Value::String(text)) => json!({"type": "text", "value": text}),
                    other => json!({"type": "json", "value": other.unwrap_or(Value::Null)}),
                }
            };
            part.insert("type".to_string(), json!("tool-result"));
            part.insert("output".to_string(), output);
            Some(pick(
                part,
                &[
                    "type",
                    "toolCallId",
                    "toolName",
                    "output",
                    "providerOptions",
                ],
            ))
        }
        _ => Some(part),
    }
}

/// `keys` of `part`, in that order; the rest are dropped.
fn pick(mut part: Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|key| {
            part.shift_remove(*key)
                .map(|value| (key.to_string(), value))
        })
        .collect()
}

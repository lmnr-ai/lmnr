//! Vercel AI SDK (v5+) assistant turns in the shape the SDK re-sends them.
//!
//! An LLM span's output is the step's content parts as returned; the next
//! step's prompt is built from them by `toResponseMessages` and
//! `convertToLanguageModelPrompt`, which keep a fixed set of fields per part
//! type, rename `providerMetadata` to `providerOptions`, and drop sources and
//! empty text. Rewriting both sides to the prompt shape lets a turn and its
//! copy in the next input hash the same. lmnr-ts records outputs in this shape
//! already; this covers SDKs that record the parts as returned.

use serde_json::{Map, Value};

/// Fields the prompt keeps, per part type. Other types (files, provider-run
/// tool results) only get the `providerOptions` rename.
fn prompt_keys(part_type: &str) -> Option<&'static [&'static str]> {
    match part_type {
        "text" | "reasoning" => Some(&["type", "text", "providerOptions"]),
        "custom" => Some(&["type", "kind", "providerOptions"]),
        "tool-call" => Some(&[
            "type",
            "toolCallId",
            "toolName",
            "input",
            "providerExecuted",
            "providerOptions",
        ]),
        _ => None,
    }
}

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
                        || matches!(
                            part_type(part),
                            "tool-call" | "source" | "custom" | "tool-approval-request"
                        )
                        || (part_type(part) == "reasoning" && part.contains_key("text"))
                })
            })
}

/// Sources and approval requests never reach the model; neither does empty
/// text without provider data.
fn is_response_only(part: &Map<String, Value>) -> bool {
    match part_type(part) {
        "source" | "tool-approval-request" => true,
        "text" => {
            part.get("text").and_then(Value::as_str) == Some("")
                && !part.contains_key("providerMetadata")
                && !part.contains_key("providerOptions")
        }
        _ => false,
    }
}

/// `toResponseMessages` sends an invalid call's unparsable input as `{}`.
/// `typeof` is `"object"` for `null` and arrays too, so those stay.
fn has_unsendable_input(part: &Map<String, Value>) -> bool {
    part_type(part) == "tool-call"
        && part.get("invalid") == Some(&Value::Bool(true))
        && !matches!(
            part.get("input"),
            Some(Value::Object(_) | Value::Array(_) | Value::Null)
        )
}

/// Whether [`normalize`] would change an [`is_ai_sdk_assistant`] message.
pub(super) fn needs_normalizing(parts: &[Value]) -> bool {
    parts.iter().filter_map(Value::as_object).any(|part| {
        is_response_only(part)
            || part.contains_key("providerMetadata")
            || has_unsendable_input(part)
            || prompt_keys(part_type(part))
                .is_some_and(|keys| part.keys().any(|key| !keys.contains(&key.as_str())))
    })
}

/// Rewrites the parts of an [`is_ai_sdk_assistant`] message to the prompt shape.
pub(super) fn normalize(parts: &mut Vec<Value>) {
    parts.retain(|part| !part.as_object().is_some_and(is_response_only));
    for part in parts.iter_mut().filter_map(Value::as_object_mut) {
        if has_unsendable_input(part) {
            part.insert("input".to_string(), Value::Object(Map::new()));
        }
        if let Some(metadata) = part.shift_remove("providerMetadata")
            && !part.contains_key("providerOptions")
        {
            part.insert("providerOptions".to_string(), metadata);
        }
        if let Some(keys) = prompt_keys(part_type(part)) {
            let mut kept = Map::new();
            for key in keys {
                if let Some(value) = part.shift_remove(*key) {
                    kept.insert(key.to_string(), value);
                }
            }
            *part = kept;
        }
    }
}

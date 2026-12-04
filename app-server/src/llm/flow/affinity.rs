//! The model server's routing key for a flow call, read from the call's body.
//!
//! Signals runs open their first user message with the trace inside
//! `<trace>…</trace>`, and every step of a run re-sends that message. Keying on
//! the trace keeps a run on the replica that cached its prefix, and spreads
//! different traces over replicas, whoever built the body. Calls without a
//! trace get no key: a key shared by unrelated calls pins them to one replica.

use std::borrow::Cow;

use serde_json::Value;
use sha3::{Digest, Sha3_256};

const TRACE_OPEN: &str = "<trace>";
const TRACE_CLOSE: &str = "</trace>";

/// Hex of the first 16 digest bytes of the first user message's trace, up to
/// the first `</trace>` after it. `None` without a trace or with an empty one.
pub(super) fn trace_key(body: &Value) -> Option<String> {
    let first_user = body
        .get("messages")?
        .as_array()?
        .iter()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))?;
    let text = message_text(first_user)?;
    let start = text.find(TRACE_OPEN)? + TRACE_OPEN.len();
    let end = start + text[start..].find(TRACE_CLOSE)?;
    let trace = text[start..end].trim();
    if trace.is_empty() {
        return None;
    }
    Some(hex::encode(&Sha3_256::digest(trace.as_bytes())[..16]))
}

/// A plain string content, or the text parts of a content array, joined.
fn message_text(message: &Value) -> Option<Cow<'_, str>> {
    match message.get("content")? {
        Value::String(text) => Some(Cow::Borrowed(text)),
        Value::Array(parts) => Some(Cow::Owned(
            parts
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect(),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn run(trace: &str, prompt: &str) -> Value {
        json!({"messages": [
            {"role": "system", "content": "You find failures in traces."},
            {"role": "user", "content": format!("Below is the full trace data:\n<trace>\n{trace}\n</trace>\n{prompt}")},
        ]})
    }

    #[test]
    fn later_steps_of_a_run_keep_the_key() {
        let first = run("span 1", "Did the agent loop?");
        let mut later = first.clone();
        later["messages"].as_array_mut().unwrap().extend([
            json!({"role": "assistant", "content": null, "tool_calls": []}),
            json!({"role": "tool", "content": "<trace>other</trace>"}),
            json!({"role": "user", "content": "<trace>another</trace>"}),
        ]);
        assert!(trace_key(&first).is_some());
        assert_eq!(trace_key(&first), trace_key(&later));
    }

    #[test]
    fn the_trace_decides_the_key_not_the_prompt() {
        assert_ne!(
            trace_key(&run("span 1", "p")),
            trace_key(&run("span 2", "p"))
        );
        assert_eq!(
            trace_key(&run("span 1", "Did the agent loop?")),
            trace_key(&run("span 1", "Was the user upset?"))
        );
    }

    #[test]
    fn text_parts_read_like_a_string() {
        let parts = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Below is the full trace data:\n<trace>\nspan 1"},
            {"type": "text", "text": "\n</trace>\nDid the agent loop?"},
        ]}]});
        assert_eq!(
            trace_key(&parts),
            trace_key(&run("span 1", "Did the agent loop?"))
        );
    }

    #[test]
    fn calls_without_a_trace_get_no_key() {
        let keep_rules = json!({"messages": [{"role": "user", "content": "Write keep rules."}]});
        assert_eq!(trace_key(&keep_rules), None);
        assert_eq!(trace_key(&run("  \n", "p")), None);
        assert_eq!(
            trace_key(&json!({"messages": [{"role": "user", "content": "<trace> unclosed"}]})),
            None
        );
        assert_eq!(trace_key(&json!({"prompt": "no messages"})), None);
    }
}

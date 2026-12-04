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

use crate::llm::{models::ProviderRequest, openai::conversions::first_user_message_text};

const TRACE_OPEN: &str = "<trace>";
const TRACE_CLOSE: &str = "</trace>";

/// The key for a Chat Completions body: see `trace_hash_of_text`.
pub fn trace_hash(body: &Value) -> Option<String> {
    let first_user = body
        .get("messages")?
        .as_array()?
        .iter()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))?;
    trace_hash_of_text(&message_text(first_user)?)
}

/// The same key for a request before it becomes a body: the first user
/// message's text as the Chat Completions conversion builds it.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub fn trace_hash_of_request(request: &ProviderRequest) -> Option<String> {
    trace_hash_of_text(&first_user_message_text(request)?)
}

/// Hex of the first 16 digest bytes of the trace in `text`, up to the first
/// `</trace>` after `<trace>`. `None` without a trace or with an empty one.
fn trace_hash_of_text(text: &str) -> Option<String> {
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
    use crate::llm::{
        LlmRoute,
        models::{ProviderContent, ProviderFunctionResponse, ProviderPart},
        openai::conversions::provider_request_to_openai_body,
    };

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
        assert!(trace_hash(&first).is_some());
        assert_eq!(trace_hash(&first), trace_hash(&later));
    }

    #[test]
    fn the_trace_decides_the_key_not_the_prompt() {
        assert_ne!(
            trace_hash(&run("span 1", "p")),
            trace_hash(&run("span 2", "p"))
        );
        assert_eq!(
            trace_hash(&run("span 1", "Did the agent loop?")),
            trace_hash(&run("span 1", "Was the user upset?"))
        );
    }

    #[test]
    fn text_parts_read_like_a_string() {
        let parts = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Below is the full trace data:\n<trace>\nspan 1"},
            {"type": "text", "text": "\n</trace>\nDid the agent loop?"},
        ]}]});
        assert_eq!(
            trace_hash(&parts),
            trace_hash(&run("span 1", "Did the agent loop?"))
        );
    }

    #[test]
    fn a_request_hashes_like_its_body() {
        let request = ProviderRequest {
            contents: vec![ProviderContent {
                role: Some("user".to_string()),
                parts: Some(vec![
                    ProviderPart {
                        text: Some(
                            "Below is the full trace data:\n<trace>\nspan 1\n</trace>\n"
                                .to_string(),
                        ),
                        ..Default::default()
                    },
                    ProviderPart {
                        text: Some("Did the agent loop?".to_string()),
                        ..Default::default()
                    },
                ]),
            }],
            system_instruction: None,
            tools: None,
            generation_config: None,
            service_tier: None,
            affinity_key: None,
            route: LlmRoute::default(),
        };
        let body = provider_request_to_openai_body("m", &request);
        assert!(trace_hash_of_request(&request).is_some());
        assert_eq!(trace_hash_of_request(&request), trace_hash(&body));
    }

    /// The body drops thoughts, reads a role-less content as `user`, and a
    /// `user` content of only tool results becomes `tool` messages; the request
    /// hash follows all three.
    #[test]
    fn a_request_hashes_like_its_body_after_the_conversion() {
        let text = |t: &str| ProviderPart {
            text: Some(t.to_string()),
            ..Default::default()
        };
        let request = ProviderRequest {
            contents: vec![
                ProviderContent {
                    role: Some("user".to_string()),
                    parts: Some(vec![ProviderPart {
                        function_response: Some(ProviderFunctionResponse {
                            id: Some("call_1".to_string()),
                            name: "read_spans".to_string(),
                            response: json!({"spans": []}),
                        }),
                        ..Default::default()
                    }]),
                },
                ProviderContent {
                    role: None,
                    parts: Some(vec![
                        text("Below is the full trace data:\n<trace>\nspan "),
                        ProviderPart {
                            thought: Some(true),
                            ..text("a thought")
                        },
                        text("1\n</trace>\nDid the agent loop?"),
                    ]),
                },
            ],
            system_instruction: None,
            tools: None,
            generation_config: None,
            service_tier: None,
            affinity_key: None,
            route: LlmRoute::default(),
        };
        let body = provider_request_to_openai_body("m", &request);
        assert_eq!(trace_hash_of_request(&request), trace_hash(&body));
        assert_eq!(
            trace_hash_of_request(&request),
            trace_hash(&run("span 1", "Did the agent loop?"))
        );
    }

    #[test]
    fn calls_without_a_trace_get_no_key() {
        let keep_rules = json!({"messages": [{"role": "user", "content": "Write keep rules."}]});
        assert_eq!(trace_hash(&keep_rules), None);
        assert_eq!(trace_hash(&run("  \n", "p")), None);
        assert_eq!(
            trace_hash(&json!({"messages": [{"role": "user", "content": "<trace> unclosed"}]})),
            None
        );
        assert_eq!(trace_hash(&json!({"prompt": "no messages"})), None);
    }
}

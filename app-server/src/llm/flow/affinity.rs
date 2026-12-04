//! The model server's routing key for a flow call, read from the call's body.
//!
//! Signals runs put the trace, inside `<trace>…</trace>`, in the first part of
//! their first user message, and every step of a run re-sends that message.
//! Keying on the trace keeps a run on the replica that cached its prefix, and
//! spreads different traces over replicas, whoever built the body. Calls
//! without a trace get no key: a key shared by unrelated calls pins them to one
//! replica.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use sha3::{Digest, Sha3_256};

use crate::llm::models::ProviderRequest;

static TRACE_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<trace>(.*?)</trace>").unwrap());

/// The key for a Chat Completions body. The conversion joins a message's text
/// parts, so a string content starts with what was the first part.
pub fn trace_hash(body: &Value) -> Option<String> {
    let first_user = body
        .get("messages")?
        .as_array()?
        .iter()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))?;
    let first_part = match first_user.get("content")? {
        Value::String(text) => text.as_str(),
        Value::Array(parts) => parts
            .iter()
            .find_map(|part| part.get("text").and_then(Value::as_str))?,
        _ => return None,
    };
    trace_hash_of_text(first_part)
}

/// The same key for a request before it becomes a body.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub fn trace_hash_of_request(request: &ProviderRequest) -> Option<String> {
    let first_part = request
        .contents
        .iter()
        .find(|c| c.role.as_deref() == Some("user"))?
        .parts
        .iter()
        .flatten()
        .find_map(|part| part.text.as_deref())?;
    trace_hash_of_text(first_part)
}

/// Hex of the first 16 digest bytes of the first `<trace>…</trace>` in `text`.
/// `None` without a trace or with an empty one.
fn trace_hash_of_text(text: &str) -> Option<String> {
    let trace = TRACE_REGEX.captures(text)?.get(1)?.as_str().trim();
    if trace.is_empty() {
        return None;
    }
    Some(hex::encode(&Sha3_256::digest(trace.as_bytes())[..16]))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::llm::{
        LlmRoute,
        models::{ProviderContent, ProviderPart},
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
    fn the_trace_is_read_from_the_first_part() {
        let parts = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Below is the full trace data:\n<trace>\nspan 1\n</trace>\n"},
            {"type": "text", "text": "Did the agent loop?"},
        ]}]});
        assert_eq!(
            trace_hash(&parts),
            trace_hash(&run("span 1", "Did the agent loop?"))
        );
        let later_part = json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "Did the agent loop?"},
            {"type": "text", "text": "<trace>span 1</trace>"},
        ]}]});
        assert_eq!(trace_hash(&later_part), None);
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

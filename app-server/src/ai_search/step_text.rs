//! Renders one `trajectory_content` message into the text that gets embedded:
//! its prose, tool calls as `name(args)`, and tool results, without the
//! envelope keys (ids, part types, signatures) or base64 payloads that would
//! only add noise to the vector.

use serde_json::Value;

use crate::traces::prompt_hash::Role;

/// Keys whose values are identifiers or provider plumbing, never content.
const SKIP_KEYS: &[&str] = &[
    "role",
    "type",
    "id",
    "tool_use_id",
    "tool_call_id",
    "call_id",
    "signature",
    "thought_signature",
    "thoughtSignature",
    "cache_control",
    "providerOptions",
    "provider_options",
    "providerMetadata",
    "index",
    "image_url",
    "source",
    "mime_type",
    "mimeType",
    "media_type",
];

const ARG_KEYS: &[&str] = &["input", "arguments", "args"];

/// Rows that are a step of the agent's run: system prompts and tool
/// definitions are configuration, so they are never embedded.
pub fn is_step(role: i8) -> bool {
    role == Role::User as i8
        || role == Role::Assistant as i8
        || role == Role::Tool as i8
        || role == Role::Other as i8
}

/// `None` when nothing embeddable is left.
pub fn render(content: &str, role: i8, is_output: bool, max_chars: usize) -> Option<String> {
    let mut parts = Vec::new();
    match serde_json::from_str::<Value>(content) {
        Ok(value) => collect(&value, &mut parts),
        Err(_) => parts.push(content.to_string()),
    }
    let body = parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if body.is_empty() {
        return None;
    }
    let label = match role {
        _ if is_output => "Assistant",
        r if r == Role::User as i8 => "User",
        r if r == Role::Assistant as i8 => "Assistant",
        r if r == Role::Tool as i8 => "Tool result",
        _ => "Message",
    };
    Some(truncate_chars(&format!("{label}: {body}"), max_chars))
}

fn collect(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(s) => {
            if !looks_like_base64(s) {
                out.push(s.clone());
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect(v, out)),
        Value::Object(map) => {
            if let Some(name) = map.get("name").and_then(Value::as_str)
                && let Some(args) = ARG_KEYS.iter().find_map(|k| map.get(*k))
            {
                // OpenAI sends arguments as a JSON string, Anthropic as an object.
                let args = match args {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                out.push(format!("Tool call {name}({args})"));
                return;
            }
            for (key, v) in map {
                if !SKIP_KEYS.contains(&key.as_str()) {
                    collect(v, out);
                }
            }
        }
        Value::Number(n) => out.push(n.to_string()),
        Value::Bool(_) | Value::Null => {}
    }
}

fn looks_like_base64(s: &str) -> bool {
    s.len() > 256
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'-' | b'_'))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => s[..idx].to_string(),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: i8 = Role::User as i8;
    const ASSISTANT: i8 = Role::Assistant as i8;

    #[test]
    fn renders_text_and_anthropic_tool_use() {
        let content = r#"{"role":"assistant","content":[{"type":"text","text":"Checking."},{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"ls"}}]}"#;
        assert_eq!(
            render(content, ASSISTANT, false, 1000).unwrap(),
            "Assistant: Checking.\nTool call Bash({\"command\":\"ls\"})"
        );
    }

    #[test]
    fn renders_openai_tool_calls_and_tool_results() {
        let call = r#"{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"get_user","arguments":"{\"id\":7}"}}]}"#;
        assert_eq!(
            render(call, ASSISTANT, true, 1000).unwrap(),
            "Assistant: Tool call get_user({\"id\":7})"
        );
        let result = r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"c1","content":"exit 0"}]}"#;
        assert_eq!(
            render(result, Role::Tool as i8, false, 1000).unwrap(),
            "Tool result: exit 0"
        );
    }

    #[test]
    fn drops_base64_and_empty_messages() {
        let image = format!(
            r#"{{"role":"user","content":[{{"type":"image","data":"{}"}}]}}"#,
            "A".repeat(400)
        );
        assert_eq!(render(&image, USER, false, 1000), None);
        assert_eq!(
            render(r#"{"role":"user","content":""}"#, USER, false, 1000),
            None
        );
    }

    #[test]
    fn non_json_content_is_embedded_verbatim_and_truncated_on_char_boundaries() {
        assert_eq!(render("héllo wörld", USER, false, 9).unwrap(), "User: hél");
    }

    #[test]
    fn system_prompts_and_tool_definitions_are_not_steps() {
        assert!(!is_step(Role::System as i8));
        assert!(!is_step(
            crate::ch::trajectory_content::TOOL_DEFINITIONS_ROLE
        ));
        assert!(is_step(Role::Tool as i8));
    }
}

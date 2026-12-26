#![cfg_attr(not(feature = "signals"), allow(dead_code))]

//! Conversions between the internal Gemini-shaped `ProviderRequest`/`ProviderResponse`
//! types and OpenAI Chat Completions wire format.
//!
//! The internal types model tool calls/results as parts (`function_call` /
//! `function_response`) under whatever role's content array they appear in.
//! OpenAI splits them across two separate messages: the assistant message
//! carrying `tool_calls[]`, and a subsequent `role: "tool"` message keyed by
//! `tool_call_id` for each tool result. The request converter unpacks the
//! internal shape into the OpenAI shape, and the response parser does the
//! inverse.

use super::OpenAIError;
use crate::llm::models::{
    ProviderCandidate, ProviderContent, ProviderFinishReason, ProviderFunctionCall, ProviderPart,
    ProviderRequest, ProviderResponse, ProviderThinkingLevel, ProviderUsageMetadata,
};
use serde_json::{Value, json};

/// Build the OpenAI Chat Completions request body from a `ProviderRequest`.
pub fn provider_request_to_openai_body(model: &str, request: &ProviderRequest) -> Value {
    let mut messages: Vec<Value> = Vec::new();

    if let Some(sys) = request.system_instruction.as_ref() {
        let text = concat_text_parts(sys);
        if !text.is_empty() {
            messages.push(json!({
                "role": "system",
                "content": text,
            }));
        }
    }

    let replay_reasoning = crate::env::llm::OPENAI_REPLAY_REASONING_CONTENT.get();
    for content in &request.contents {
        append_content_as_messages(content, &mut messages, replay_reasoning);
    }

    let mut body = json!({
        "model": model,
        "messages": messages,
    });

    let mut has_tools = false;
    if let Some(tools) = request.tools.as_ref() {
        let tool_array: Vec<Value> = tools
            .iter()
            .flat_map(|t| &t.function_declarations)
            .map(|f| {
                json!({
                    "type": "function",
                    "function": {
                        "name": f.name,
                        "description": f.description,
                        "parameters": f.parameters,
                    },
                })
            })
            .collect();
        if !tool_array.is_empty() {
            body["tools"] = Value::Array(tool_array);
            has_tools = true;
        }
    }

    if let Some(gc) = request.generation_config.as_ref() {
        // We deliberately don't forward `temperature` / `top_p`. All
        // current call sites use the default (1.0), and several model
        // families fronted by OpenAI-compatible proxies (gpt-5 / o-series
        // / Claude 4+ with extended thinking) reject any explicit
        // non-default value with HTTP 400. Letting the upstream pick its
        // default keeps every model happy.
        if let Some(m) = gc.max_output_tokens {
            body["max_completion_tokens"] = json!(m);
        }

        // gpt-5 reasoning models reject `reasoning_effort` + function tools on
        // /v1/chat/completions (400, "use /v1/responses instead") — true for both
        // OpenAI direct and some OpenAI-compatible gateways (LAM-1771: Signals),
        // so only forward `reasoning_effort` when no tools are present, unless the
        // endpoint is known to support the combination.
        if let Some(schema) = gc.response_json_schema.as_ref() {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": {"name": "response", "schema": schema, "strict": true},
            });
        }

        let allow_reasoning_with_tools = crate::env::llm::OPENAI_ALLOW_REASONING_WITH_TOOLS.get();
        if !has_tools || allow_reasoning_with_tools {
            if let Some(tc) = gc.thinking_config.as_ref() {
                if let Some(level) = tc.thinking_level.as_ref() {
                    if let Some(effort) = thinking_level_to_effort(level) {
                        body["reasoning_effort"] = json!(effort);
                    }
                }
            }
        }
    }

    body
}

pub(crate) fn thinking_level_to_effort(level: &ProviderThinkingLevel) -> Option<&'static str> {
    match level {
        ProviderThinkingLevel::ThinkingLevelUnspecified => None,
        ProviderThinkingLevel::Minimal => Some("minimal"),
        ProviderThinkingLevel::Low => Some("low"),
        ProviderThinkingLevel::Medium => Some("medium"),
        ProviderThinkingLevel::High => Some("high"),
        // `xhigh` is OpenAI's tier above `high` (gpt-5.2+/codex-max+); models
        // without it reject the value, same pre-existing risk as `minimal`.
        ProviderThinkingLevel::XHigh => Some("xhigh"),
    }
}

fn concat_text_parts(content: &ProviderContent) -> String {
    let Some(parts) = content.parts.as_ref() else {
        return String::new();
    };
    let mut out = String::new();
    for part in parts {
        if part.thought == Some(true) {
            continue;
        }
        if let Some(t) = &part.text {
            out.push_str(t);
        }
    }
    out
}

/// Expand one internal `ProviderContent` into one (or more) OpenAI messages.
///
/// Assistant turns may contain a mix of text + `function_call` parts, and we
/// emit them as a single assistant message with both `content` and `tool_calls`.
/// Any `function_response` parts in the same content (regardless of role) are
/// flushed as separate `role: "tool"` messages keyed by `tool_call_id`.
///
/// `replay_reasoning` sends assistant thought parts back as `reasoning_content`
/// (see [`crate::env::llm::OPENAI_REPLAY_REASONING_CONTENT`]); otherwise
/// thoughts are dropped from the outbound request.
fn append_content_as_messages(
    content: &ProviderContent,
    out: &mut Vec<Value>,
    replay_reasoning: bool,
) {
    let raw_role = content.role.as_deref().unwrap_or("user");
    let role = match raw_role {
        "assistant" | "model" => "assistant",
        "system" => "system",
        // "user" or anything else (e.g. "tool" itself, "function") -> "user".
        // Tool results are detected from `function_response` parts below, not the role.
        _ => "user",
    };

    let parts = content.parts.as_ref().cloned().unwrap_or_default();

    let mut text_buf = String::new();
    let mut reasoning_buf = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut tool_results: Vec<Value> = Vec::new();

    for part in parts {
        if part.thought == Some(true) {
            if replay_reasoning && role == "assistant" {
                if let Some(t) = &part.text {
                    reasoning_buf.push_str(t);
                }
            }
            continue;
        }
        if let Some(fr) = part.function_response {
            let tool_call_id = fr.id.unwrap_or_default();
            let content_str = serde_json::to_string(&fr.response).unwrap_or("".to_string());
            tool_results.push(json!({
                "role": "tool",
                "tool_call_id": tool_call_id,
                "content": content_str,
            }));
            continue;
        }
        if let Some(fc) = part.function_call {
            let id = fc.id.unwrap_or_default();
            let args = fc.args.unwrap_or(Value::Object(Default::default()));
            let arguments_str = serde_json::to_string(&args).unwrap_or("{}".to_string());
            let mut tool_call = json!({
                "id": id,
                "type": "function",
                "function": {
                    "name": fc.name,
                    "arguments": arguments_str,
                },
            });
            if let Some(signature) = part.thought_signature {
                tool_call["extra_content"] = json!({"google": {"thought_signature": signature}});
            }
            tool_calls.push(tool_call);
            continue;
        }
        if let Some(t) = part.text {
            text_buf.push_str(&t);
        }
    }

    let has_text = !text_buf.is_empty();
    let has_tool_calls = !tool_calls.is_empty();

    if has_text || has_tool_calls {
        let mut msg = json!({"role": role});
        // OpenAI accepts `content: null` on assistant messages that only have
        // tool_calls. Otherwise send the accumulated text.
        msg["content"] = if has_text {
            Value::String(text_buf)
        } else {
            Value::Null
        };
        if has_tool_calls {
            msg["tool_calls"] = Value::Array(tool_calls);
        }
        if !reasoning_buf.is_empty() {
            msg["reasoning_content"] = Value::String(reasoning_buf);
        }
        out.push(msg);
    }

    out.extend(tool_results);
}

/// Parse an OpenAI Chat Completions response JSON into a `ProviderResponse`.
pub fn parse_openai_response(value: Value) -> Result<ProviderResponse, OpenAIError> {
    let choices = value
        .get("choices")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    let mut candidates: Vec<ProviderCandidate> = Vec::new();
    for choice in choices {
        let finish_reason = choice
            .get("finish_reason")
            .and_then(|f| f.as_str())
            .map(map_finish_reason);

        let message = choice.get("message");
        let role = message
            .and_then(|m| m.get("role"))
            .and_then(|r| r.as_str())
            .map(|_| "model".to_string());

        let mut parts: Vec<ProviderPart> = Vec::new();

        // OpenAI-compatible proxies return reasoning under `reasoning_content`
        // (DeepSeek/vLLM/Fireworks) or `reasoning` (OpenRouter); official OpenAI
        // exposes none here.
        if let Some(reasoning) = message
            .and_then(|m| m.get("reasoning_content").or_else(|| m.get("reasoning")))
            .and_then(|r| r.as_str())
        {
            if !reasoning.is_empty() {
                parts.push(ProviderPart {
                    text: Some(reasoning.to_string()),
                    thought: Some(true),
                    ..Default::default()
                });
            }
        }

        if let Some(content_val) = message.and_then(|m| m.get("content")) {
            if let Some(text) = content_val.as_str() {
                if !text.is_empty() {
                    parts.push(ProviderPart {
                        text: Some(text.to_string()),
                        ..Default::default()
                    });
                }
            } else if let Some(arr) = content_val.as_array() {
                // OpenAI also supports `content: [{type: "text", text: "..."}, ...]`
                // when sending multimodal input; some upstream proxies echo it.
                let mut combined = String::new();
                for piece in arr {
                    if let Some(t) = piece
                        .get("text")
                        .and_then(|x| x.as_str())
                        .or_else(|| piece.as_str())
                    {
                        combined.push_str(t);
                    }
                }
                if !combined.is_empty() {
                    parts.push(ProviderPart {
                        text: Some(combined),
                        ..Default::default()
                    });
                }
            }
        }

        if let Some(tool_calls) = message
            .and_then(|m| m.get("tool_calls"))
            .and_then(|t| t.as_array())
        {
            for tc in tool_calls {
                let id = tc.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
                let func = tc.get("function");
                let name = func
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                let args = func
                    .and_then(|f| f.get("arguments"))
                    .and_then(|a| a.as_str())
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .or_else(|| {
                        // Some gateways pre-parse `arguments` into an object.
                        func.and_then(|f| f.get("arguments")).cloned()
                    });
                parts.push(ProviderPart {
                    function_call: Some(ProviderFunctionCall { id, name, args }),
                    thought_signature: tc
                        .pointer("/extra_content/google/thought_signature")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ..Default::default()
                });
            }
        }

        candidates.push(ProviderCandidate {
            content: Some(ProviderContent {
                role,
                parts: Some(parts),
            }),
            finish_reason,
        });
    }

    let usage = value.get("usage").map(parse_usage);
    let model_version = value
        .get("model")
        .and_then(|m| m.as_str())
        .map(|s| s.to_string());

    Ok(ProviderResponse {
        candidates: if candidates.is_empty() {
            None
        } else {
            Some(candidates)
        },
        usage_metadata: usage,
        model_version,
    })
}

pub(super) fn map_finish_reason(s: &str) -> ProviderFinishReason {
    match s {
        "stop" | "tool_calls" | "function_call" => ProviderFinishReason::Stop,
        "length" => ProviderFinishReason::MaxTokens,
        "content_filter" => ProviderFinishReason::Safety,
        other => ProviderFinishReason::Other(other.to_string()),
    }
}

pub(super) fn parse_usage(usage: &Value) -> ProviderUsageMetadata {
    let prompt_tokens = usage
        .get("prompt_tokens")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let completion_tokens = usage
        .get("completion_tokens")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let total_tokens = usage
        .get("total_tokens")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let cached_tokens = usage
        .get("prompt_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);

    ProviderUsageMetadata {
        prompt_token_count: prompt_tokens,
        candidates_token_count: completion_tokens,
        total_token_count: total_tokens,
        cache_read_input_tokens: cached_tokens,
        cache_creation_input_tokens: None,
        reasoning_token_count: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::LlmRoute;
    use crate::llm::models::{
        ProviderContent, ProviderFunctionDeclaration, ProviderFunctionResponse,
        ProviderGenerationConfig, ProviderPart, ProviderRequest, ProviderThinkingConfig,
        ProviderThinkingLevel, ProviderTool,
    };

    fn text_part(s: &str) -> ProviderPart {
        ProviderPart {
            text: Some(s.to_string()),
            ..Default::default()
        }
    }

    fn user(text: &str) -> ProviderContent {
        ProviderContent {
            role: Some("user".to_string()),
            parts: Some(vec![text_part(text)]),
        }
    }

    fn assistant_with_tool_call(id: Option<&str>, name: &str, args: Value) -> ProviderContent {
        ProviderContent {
            role: Some("model".to_string()),
            parts: Some(vec![ProviderPart {
                function_call: Some(ProviderFunctionCall {
                    id: id.map(|s| s.to_string()),
                    name: name.to_string(),
                    args: Some(args),
                }),
                ..Default::default()
            }]),
        }
    }

    fn tool_response(id: Option<&str>, name: &str, response: Value) -> ProviderContent {
        ProviderContent {
            role: Some("user".to_string()),
            parts: Some(vec![ProviderPart {
                function_response: Some(ProviderFunctionResponse {
                    id: id.map(|s| s.to_string()),
                    name: name.to_string(),
                    response,
                }),
                ..Default::default()
            }]),
        }
    }

    #[test]
    fn maps_system_and_user_messages() {
        let req = ProviderRequest {
            contents: vec![user("Hello")],
            system_instruction: Some(ProviderContent {
                role: None,
                parts: Some(vec![text_part("Be terse")]),
            }),
            tools: None,
            generation_config: None,
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };
        let body = provider_request_to_openai_body("gpt-5-mini", &req);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "Be terse");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "Hello");
        assert_eq!(body["model"], "gpt-5-mini");
    }

    #[test]
    fn multi_turn_with_tool_call_and_tool_result() {
        let req = ProviderRequest {
            contents: vec![
                user("Find weather"),
                assistant_with_tool_call(Some("call_1"), "get_weather", json!({"city": "SF"})),
                tool_response(Some("call_1"), "get_weather", json!({"temp": 60})),
                user("Thanks"),
            ],
            system_instruction: None,
            tools: None,
            generation_config: None,
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };
        let body = provider_request_to_openai_body("gpt-5", &req);
        let messages = body["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"], "Find weather");
        assert_eq!(messages[1]["role"], "assistant");
        assert!(messages[1]["content"].is_null());
        let tc = &messages[1]["tool_calls"][0];
        assert_eq!(tc["id"], "call_1");
        assert_eq!(tc["function"]["name"], "get_weather");
        assert_eq!(tc["function"]["arguments"], "{\"city\":\"SF\"}");
        assert_eq!(messages[2]["role"], "tool");
        assert_eq!(messages[2]["tool_call_id"], "call_1");
        assert_eq!(messages[2]["content"], "{\"temp\":60}");
        assert_eq!(messages[3]["role"], "user");
        assert_eq!(messages[3]["content"], "Thanks");
    }

    #[test]
    fn tools_are_translated_to_chat_completions_shape() {
        let req = ProviderRequest {
            contents: vec![user("hi")],
            system_instruction: None,
            tools: Some(vec![ProviderTool {
                function_declarations: vec![ProviderFunctionDeclaration {
                    name: "lookup".to_string(),
                    description: "find a thing".to_string(),
                    parameters: json!({"type": "object", "properties": {}}),
                }],
            }]),
            generation_config: None,
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };
        let body = provider_request_to_openai_body("gpt-5", &req);
        let tools = body["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "lookup");
        assert_eq!(tools[0]["function"]["description"], "find a thing");
    }

    #[test]
    fn thinking_forwarded_without_tools_and_sampling_params_dropped() {
        let req = ProviderRequest {
            contents: vec![user("hi")],
            system_instruction: None,
            tools: None,
            generation_config: Some(ProviderGenerationConfig {
                temperature: Some(0.5),
                top_p: Some(0.5),
                max_output_tokens: Some(100),
                thinking_config: Some(ProviderThinkingConfig {
                    include_thoughts: Some(true),
                    thinking_level: Some(ProviderThinkingLevel::High),
                }),
                ..Default::default()
            }),
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };

        // No tools: reasoning_effort forwarded.
        let body = provider_request_to_openai_body("gpt-5", &req);
        assert_eq!(body["reasoning_effort"], "high");

        assert_eq!(body["max_completion_tokens"], 100);
        assert!(body.get("max_tokens").is_none());
        // We never forward sampling params — see provider_request_to_openai_body.
        assert!(body.get("temperature").is_none());
        assert!(body.get("top_p").is_none());
    }

    #[test]
    fn response_schema_becomes_strict_response_format_and_keeps_reasoning() {
        let schema = json!({"type": "object", "properties": {"a": {"type": "string"}},
                            "required": ["a"], "additionalProperties": false});
        let req = ProviderRequest {
            contents: vec![user("hi")],
            system_instruction: None,
            tools: None,
            generation_config: Some(ProviderGenerationConfig {
                response_json_schema: Some(schema.clone()),
                thinking_config: Some(ProviderThinkingConfig {
                    include_thoughts: None,
                    thinking_level: Some(ProviderThinkingLevel::Low),
                }),
                ..Default::default()
            }),
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };
        let body = provider_request_to_openai_body("gpt-6-luna", &req);
        assert_eq!(body["response_format"]["type"], "json_schema");
        assert_eq!(body["response_format"]["json_schema"]["strict"], true);
        assert_eq!(body["response_format"]["json_schema"]["schema"], schema);
        // No tools, so the effort is forwarded.
        assert_eq!(body["reasoning_effort"], "low");
    }

    #[test]
    fn reasoning_effort_dropped_when_tools_present() {
        let req = ProviderRequest {
            contents: vec![user("hi")],
            system_instruction: None,
            tools: Some(vec![ProviderTool {
                function_declarations: vec![ProviderFunctionDeclaration {
                    name: "lookup".to_string(),
                    description: "find a thing".to_string(),
                    parameters: json!({"type": "object", "properties": {}}),
                }],
            }]),
            generation_config: Some(ProviderGenerationConfig {
                max_output_tokens: Some(100),
                thinking_config: Some(ProviderThinkingConfig {
                    include_thoughts: Some(true),
                    thinking_level: Some(ProviderThinkingLevel::High),
                }),
                ..Default::default()
            }),
            affinity_key: None,
            route: LlmRoute::default(),
            flow_priority: None,
        };

        // Function tools + reasoning_effort 400s on gpt-5 chat/completions, on
        // OpenAI direct and some OpenAI-compatible gateways (LAM-1771: Signals).
        let body = provider_request_to_openai_body("gpt-5", &req);
        assert!(body.get("reasoning_effort").is_none());
        assert!(body.get("tools").is_some());
    }

    #[test]
    fn parses_text_response() {
        let value = json!({
            "model": "gpt-5-mini",
            "choices": [{
                "message": {"role": "assistant", "content": "hello there"},
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15,
                "prompt_tokens_details": {"cached_tokens": 4}
            }
        });
        let resp = parse_openai_response(value).unwrap();
        let cand = &resp.candidates.as_ref().unwrap()[0];
        let parts = cand.content.as_ref().unwrap().parts.as_ref().unwrap();
        assert_eq!(parts[0].text.as_deref(), Some("hello there"));
        assert_eq!(cand.finish_reason, Some(ProviderFinishReason::Stop));
        let usage = resp.usage_metadata.unwrap();
        assert_eq!(usage.prompt_token_count, Some(10));
        assert_eq!(usage.candidates_token_count, Some(5));
        assert_eq!(usage.total_token_count, Some(15));
        assert_eq!(usage.cache_read_input_tokens, Some(4));
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(resp.model_version.as_deref(), Some("gpt-5-mini"));
    }

    #[test]
    fn parses_reasoning_content_as_thought() {
        // OpenAI-compatible gateways (Fireworks GLM, DeepSeek) return reasoning
        // under `message.reasoning_content` on non-streaming responses.
        let value = json!({
            "model": "glm-4.6",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "reasoning_content": "let me think",
                    "content": "answer"
                },
                "finish_reason": "stop"
            }]
        });
        let resp = parse_openai_response(value).unwrap();
        let cand = &resp.candidates.as_ref().unwrap()[0];
        let parts = cand.content.as_ref().unwrap().parts.as_ref().unwrap();
        assert!(
            parts
                .iter()
                .any(|p| p.thought == Some(true) && p.text.as_deref() == Some("let me think"))
        );
        assert!(parts.iter().any(|p| p.text.as_deref() == Some("answer")));
    }

    #[test]
    fn reasoning_replayed_as_reasoning_content_only_when_enabled() {
        let content = ProviderContent {
            role: Some("model".to_string()),
            parts: Some(vec![
                ProviderPart {
                    text: Some("let me think".to_string()),
                    thought: Some(true),
                    ..Default::default()
                },
                ProviderPart {
                    function_call: Some(ProviderFunctionCall {
                        id: Some("call_1".to_string()),
                        name: "grep".to_string(),
                        args: Some(json!({"searches": []})),
                    }),
                    ..Default::default()
                },
            ]),
        };

        let mut replayed = Vec::new();
        append_content_as_messages(&content, &mut replayed, true);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0]["role"], "assistant");
        assert_eq!(replayed[0]["reasoning_content"], "let me think");
        assert_eq!(replayed[0]["tool_calls"][0]["id"], "call_1");

        let mut stripped = Vec::new();
        append_content_as_messages(&content, &mut stripped, false);
        assert_eq!(stripped.len(), 1);
        assert!(stripped[0].get("reasoning_content").is_none());
    }

    #[test]
    fn reasoning_never_replayed_on_user_messages() {
        // Non-assistant roles never emit `reasoning_content`.
        let content = ProviderContent {
            role: Some("user".to_string()),
            parts: Some(vec![
                ProviderPart {
                    text: Some("stray thought".to_string()),
                    thought: Some(true),
                    ..Default::default()
                },
                text_part("hello"),
            ]),
        };
        let mut out = Vec::new();
        append_content_as_messages(&content, &mut out, true);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["content"], "hello");
        assert!(out[0].get("reasoning_content").is_none());
    }

    #[test]
    fn parses_tool_call_response_with_finish_reason_tool_calls() {
        let value = json!({
            "model": "gpt-5",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_abc",
                        "type": "function",
                        "function": {
                            "name": "get_weather",
                            "arguments": "{\"city\": \"SF\"}"
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3}
        });
        let resp = parse_openai_response(value).unwrap();
        let cand = &resp.candidates.as_ref().unwrap()[0];
        assert_eq!(cand.finish_reason, Some(ProviderFinishReason::Stop));
        let parts = cand.content.as_ref().unwrap().parts.as_ref().unwrap();
        let fc = parts[0].function_call.as_ref().unwrap();
        assert_eq!(fc.id.as_deref(), Some("call_abc"));
        assert_eq!(fc.name, "get_weather");
        assert_eq!(fc.args.as_ref().unwrap()["city"], "SF");
    }

    #[test]
    fn tool_call_thought_signatures_roundtrip() {
        let calls = json!([
            {"id": "one", "type": "function", "function": {"name": "first", "arguments": "{\"n\":1}"}, "extra_content": {"google": {"thought_signature": "sig-one"}}},
            {"id": "two", "type": "function", "function": {"name": "second", "arguments": "{\"n\":2}"}},
            {"id": "three", "type": "function", "function": {"name": "third", "arguments": "{\"n\":3}"}, "extra_content": {"google": {"thought_signature": "sig-three"}}}
        ]);
        let response = parse_openai_response(json!({"choices": [{"message": {
            "role": "assistant", "tool_calls": calls
        }}]}))
        .unwrap();
        let content = response.candidates.unwrap().remove(0).content.unwrap();
        let parts = content.parts.as_ref().unwrap();
        assert_eq!(parts[0].thought_signature.as_deref(), Some("sig-one"));
        assert_eq!(parts[1].thought_signature, None);
        assert_eq!(parts[2].thought_signature.as_deref(), Some("sig-three"));

        let mut messages = Vec::new();
        append_content_as_messages(&content, &mut messages, false);
        assert_eq!(messages[0]["tool_calls"], calls);
    }

    #[test]
    fn malformed_tool_call_thought_signatures_are_ignored() {
        for extra in [
            json!(null),
            json!("bad"),
            json!({"google": null}),
            json!({"google": "bad"}),
            json!({"google": {"thought_signature": null}}),
            json!({"google": {"thought_signature": 42}}),
            json!({"google": {"thought_signature": {}}}),
        ] {
            let response = parse_openai_response(json!({"choices": [{"message": {
                "role": "assistant", "tool_calls": [{"id": "one", "type": "function",
                    "function": {"name": "first", "arguments": "{}"}, "extra_content": extra}]
            }}]}))
            .unwrap();
            let content = response.candidates.unwrap().remove(0).content.unwrap();
            assert_eq!(content.parts.as_ref().unwrap()[0].thought_signature, None);
            let mut messages = Vec::new();
            append_content_as_messages(&content, &mut messages, false);
            assert!(messages[0]["tool_calls"][0].get("extra_content").is_none());
        }
    }

    #[test]
    fn maps_finish_reason_variants() {
        assert_eq!(map_finish_reason("stop"), ProviderFinishReason::Stop);
        assert_eq!(map_finish_reason("tool_calls"), ProviderFinishReason::Stop);
        assert_eq!(map_finish_reason("length"), ProviderFinishReason::MaxTokens);
        assert_eq!(
            map_finish_reason("content_filter"),
            ProviderFinishReason::Safety
        );
        assert_eq!(
            map_finish_reason("weird"),
            ProviderFinishReason::Other("weird".to_string())
        );
    }
}

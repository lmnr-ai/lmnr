#![cfg_attr(not(feature = "signals"), allow(dead_code))]

//! Conversions between the shared `Provider*` types and the Gemini wire types.
//! Each one destructures its source and lists every target field (no
//! `..Default::default()`), so a field added on either side fails to compile
//! until it is mapped here.

use super::*;
use crate::llm::models::*;

impl From<&ProviderRequest> for GenerateContentRequest {
    fn from(request: &ProviderRequest) -> Self {
        let ProviderRequest {
            contents,
            system_instruction,
            tools,
            generation_config,
            service_tier,
            affinity_key: _,
            route: _,
        } = request;
        GenerateContentRequest {
            contents: contents.iter().map(Into::into).collect(),
            generation_config: generation_config.as_ref().map(Into::into),
            system_instruction: system_instruction.as_ref().map(Into::into),
            tools: tools
                .as_ref()
                .map(|tools| tools.iter().map(Into::into).collect()),
            service_tier: service_tier.clone(),
        }
    }
}

impl From<ProviderRequestItem> for InlineRequestItem {
    fn from(item: ProviderRequestItem) -> Self {
        let ProviderRequestItem { request, metadata } = item;
        InlineRequestItem {
            request: (&request).into(),
            metadata,
        }
    }
}

impl From<&ProviderContent> for Content {
    fn from(content: &ProviderContent) -> Self {
        let ProviderContent { role, parts } = content;
        Content {
            role: role.clone(),
            parts: parts
                .as_ref()
                .map(|parts| parts.iter().map(Into::into).collect()),
        }
    }
}

impl From<&ProviderPart> for Part {
    fn from(part: &ProviderPart) -> Self {
        let ProviderPart {
            text,
            function_call,
            function_response,
            thought,
            thought_signature,
        } = part;
        Part {
            text: text.clone(),
            inline_data: None,
            function_call: function_call.as_ref().map(Into::into),
            function_response: function_response.as_ref().map(Into::into),
            file_data: None,
            executable_code: None,
            code_execution_result: None,
            thought: *thought,
            thought_signature: thought_signature.clone(),
            video_metadata: None,
        }
    }
}

impl From<&ProviderFunctionCall> for FunctionCall {
    fn from(call: &ProviderFunctionCall) -> Self {
        let ProviderFunctionCall { id, name, args } = call;
        FunctionCall {
            id: id.clone(),
            name: name.clone(),
            args: args.clone(),
        }
    }
}

impl From<&ProviderFunctionResponse> for FunctionResponse {
    fn from(response: &ProviderFunctionResponse) -> Self {
        let ProviderFunctionResponse { id, name, response } = response;
        FunctionResponse {
            id: id.clone(),
            name: name.clone(),
            response: response.clone(),
        }
    }
}

impl From<&ProviderTool> for Tool {
    fn from(tool: &ProviderTool) -> Self {
        let ProviderTool {
            function_declarations,
        } = tool;
        Tool {
            function_declarations: function_declarations.iter().map(Into::into).collect(),
        }
    }
}

impl From<&ProviderFunctionDeclaration> for FunctionDeclaration {
    fn from(declaration: &ProviderFunctionDeclaration) -> Self {
        let ProviderFunctionDeclaration {
            name,
            description,
            parameters,
        } = declaration;
        FunctionDeclaration {
            name: name.clone(),
            description: description.clone(),
            parameters: parameters.clone(),
        }
    }
}

impl From<&ProviderGenerationConfig> for GenerationConfig {
    fn from(config: &ProviderGenerationConfig) -> Self {
        let ProviderGenerationConfig {
            temperature,
            top_p,
            top_k,
            max_output_tokens,
            thinking_config,
            response_json_schema,
            response_mime_type,
        } = config;
        GenerationConfig {
            temperature: *temperature,
            top_p: *top_p,
            top_k: *top_k,
            max_output_tokens: *max_output_tokens,
            stop_sequences: None,
            thinking_config: thinking_config.as_ref().map(Into::into),
            response_json_schema: response_json_schema.clone(),
            response_mime_type: response_mime_type.clone(),
        }
    }
}

impl From<&ProviderThinkingConfig> for ThinkingConfig {
    fn from(config: &ProviderThinkingConfig) -> Self {
        let ProviderThinkingConfig {
            include_thoughts,
            thinking_level,
        } = config;
        ThinkingConfig {
            include_thoughts: *include_thoughts,
            thinking_level: thinking_level.as_ref().map(Into::into),
        }
    }
}

impl From<&ProviderThinkingLevel> for ThinkingLevel {
    fn from(level: &ProviderThinkingLevel) -> Self {
        match level {
            ProviderThinkingLevel::ThinkingLevelUnspecified => {
                ThinkingLevel::ThinkingLevelUnspecified
            }
            ProviderThinkingLevel::Minimal => ThinkingLevel::Minimal,
            ProviderThinkingLevel::Low => ThinkingLevel::Low,
            ProviderThinkingLevel::Medium => ThinkingLevel::Medium,
            // Gemini has no tier above HIGH.
            ProviderThinkingLevel::High | ProviderThinkingLevel::XHigh => ThinkingLevel::High,
        }
    }
}

impl From<Content> for ProviderContent {
    fn from(content: Content) -> Self {
        let Content { role, parts } = content;
        ProviderContent {
            role,
            parts: parts.map(|parts| parts.into_iter().map(Into::into).collect()),
        }
    }
}

impl From<Part> for ProviderPart {
    fn from(part: Part) -> Self {
        // Media and code-execution parts have no shared equivalent.
        let Part {
            text,
            inline_data: _,
            function_call,
            function_response,
            file_data: _,
            executable_code: _,
            code_execution_result: _,
            thought,
            thought_signature,
            video_metadata: _,
        } = part;
        ProviderPart {
            text,
            function_call: function_call.map(Into::into),
            function_response: function_response.map(Into::into),
            thought,
            thought_signature,
        }
    }
}

impl From<FunctionCall> for ProviderFunctionCall {
    fn from(call: FunctionCall) -> Self {
        let FunctionCall { id, name, args } = call;
        ProviderFunctionCall { id, name, args }
    }
}

impl From<FunctionResponse> for ProviderFunctionResponse {
    fn from(response: FunctionResponse) -> Self {
        let FunctionResponse { id, name, response } = response;
        ProviderFunctionResponse { id, name, response }
    }
}

impl From<GenerateContentResponse> for ProviderResponse {
    fn from(resp: GenerateContentResponse) -> Self {
        ProviderResponse {
            candidates: resp.candidates.map(|cands| {
                cands
                    .into_iter()
                    .map(|c| ProviderCandidate {
                        content: c.content.map(Into::into),
                        finish_reason: c.finish_reason.map(|fr| match fr {
                            FinishReason::ModelResponse(fr) => match fr {
                                GeminiFinishReason::Stop
                                | GeminiFinishReason::FinishReasonUnspecified => {
                                    ProviderFinishReason::Stop
                                }
                                GeminiFinishReason::MaxTokens => ProviderFinishReason::MaxTokens,
                                GeminiFinishReason::Safety
                                | GeminiFinishReason::ImageSafety
                                | GeminiFinishReason::Blocklist
                                | GeminiFinishReason::Spii
                                | GeminiFinishReason::ProhibitedContent
                                | GeminiFinishReason::ImageProhibitedContent => {
                                    ProviderFinishReason::Safety
                                }
                                GeminiFinishReason::MalformedFunctionCall => {
                                    ProviderFinishReason::MalformedFunctionCall
                                }
                                _ => ProviderFinishReason::Other(format!("{:?}", fr)),
                            },
                            FinishReason::Unknown(s) => ProviderFinishReason::Other(s),
                        }),
                    })
                    .collect()
            }),
            usage_metadata: resp.usage_metadata.map(|u| ProviderUsageMetadata {
                prompt_token_count: u.prompt_token_count,
                // Include thoughts tokens in output token count (thinking mode)
                candidates_token_count: match (u.candidates_token_count, u.thoughts_token_count) {
                    (None, None) => None,
                    (c, t) => Some(c.unwrap_or(0).saturating_add(t.unwrap_or(0))),
                },
                total_token_count: u.total_token_count,
                cache_read_input_tokens: u.cache_tokens_details.as_ref().map(|details| {
                    details
                        .iter()
                        .filter_map(|modality_entry| {
                            match modality_entry.modality {
                                Modality::Gemini(GeminiModality::Text) => {
                                    Some(modality_entry.token_count as i32)
                                }
                                // ignore other modalities for now
                                _ => None,
                            }
                        })
                        .sum()
                }),
                cache_creation_input_tokens: None,
                reasoning_token_count: u.thoughts_token_count,
            }),
            model_version: resp.model_version,
        }
    }
}

impl From<ErrorInfo> for ProviderErrorInfo {
    fn from(err: ErrorInfo) -> Self {
        ProviderErrorInfo {
            code: err.code,
            message: err.message,
        }
    }
}

impl From<GenerateContentBatchOutput> for ProviderBatchOutput {
    fn from(output: GenerateContentBatchOutput) -> Self {
        ProviderBatchOutput {
            responses: output
                .inlined_responses
                .inlined_responses
                .into_iter()
                .map(|r| ProviderInlineResponse {
                    response: r.response.map(Into::into),
                    error: r.error.map(Into::into),
                    metadata: r.metadata,
                })
                .collect(),
        }
    }
}

impl From<JobState> for ProviderBatchState {
    fn from(state: JobState) -> Self {
        match state {
            JobState::BATCH_STATE_UNSPECIFIED => ProviderBatchState::Unspecified,
            JobState::BATCH_STATE_PENDING => ProviderBatchState::Pending,
            JobState::BATCH_STATE_RUNNING => ProviderBatchState::Running,
            JobState::BATCH_STATE_SUCCEEDED => ProviderBatchState::Succeeded,
            JobState::BATCH_STATE_FAILED => ProviderBatchState::Failed,
            JobState::BATCH_STATE_CANCELLED => ProviderBatchState::Cancelled,
            JobState::BATCH_STATE_EXPIRED => ProviderBatchState::Expired,
        }
    }
}

impl From<Operation> for ProviderBatchOperation {
    fn from(op: Operation) -> Self {
        let state = op.metadata.map(|m| m.state.into());
        ProviderBatchOperation {
            name: op.name,
            done: op.done,
            response: op.response.map(Into::into),
            error: op.error.map(Into::into),
            state,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(s: &str) -> ProviderPart {
        ProviderPart {
            text: Some(s.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn request_maps_to_the_gemini_wire_format() {
        let request = ProviderRequest {
            contents: vec![ProviderContent {
                role: Some("user".to_string()),
                parts: Some(vec![
                    text("hi"),
                    ProviderPart {
                        function_call: Some(ProviderFunctionCall {
                            id: None,
                            name: "lookup".to_string(),
                            args: Some(json!({"q": "x"})),
                        }),
                        thought_signature: Some("sig".to_string()),
                        ..Default::default()
                    },
                ]),
            }],
            system_instruction: Some(ProviderContent {
                role: None,
                parts: Some(vec![text("be brief")]),
            }),
            tools: Some(vec![ProviderTool {
                function_declarations: vec![ProviderFunctionDeclaration {
                    name: "lookup".to_string(),
                    description: "Look up".to_string(),
                    parameters: json!({"type": "object"}),
                }],
            }]),
            generation_config: Some(ProviderGenerationConfig {
                max_output_tokens: Some(100),
                thinking_config: Some(ProviderThinkingConfig {
                    include_thoughts: None,
                    thinking_level: Some(ProviderThinkingLevel::Low),
                }),
                response_json_schema: Some(json!({"type": "object"})),
                response_mime_type: Some("application/json".to_string()),
                ..Default::default()
            }),
            service_tier: Some(FLEX_SERVICE_TIER.to_string()),
            affinity_key: Some("key".to_string()),
            route: Default::default(),
        };

        let wire = serde_json::to_value(GenerateContentRequest::from(&request)).unwrap();
        assert_eq!(
            wire,
            json!({
                "contents": [{
                    "role": "user",
                    "parts": [
                        {"text": "hi"},
                        {
                            "functionCall": {"name": "lookup", "args": {"q": "x"}},
                            "thoughtSignature": "sig"
                        }
                    ]
                }],
                "systemInstruction": {"parts": [{"text": "be brief"}]},
                "tools": [{"functionDeclarations": [{
                    "name": "lookup",
                    "description": "Look up",
                    "parameters": {"type": "object"}
                }]}],
                "generationConfig": {
                    "maxOutputTokens": 100,
                    "thinkingConfig": {"thinkingLevel": "LOW"},
                    "responseJsonSchema": {"type": "object"},
                    "responseMimeType": "application/json"
                },
                "serviceTier": "flex"
            })
        );
    }

    #[test]
    fn xhigh_thinking_level_collapses_to_high() {
        assert!(matches!(
            ThinkingLevel::from(&ProviderThinkingLevel::XHigh),
            ThinkingLevel::High
        ));
    }

    #[test]
    fn response_content_keeps_text_thoughts_and_calls() {
        let response: GenerateContentResponse = serde_json::from_value(json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": [
                        {"text": "thinking...", "thought": true},
                        {"inlineData": {"mimeType": "image/png", "data": "AAAA"}},
                        {
                            "functionCall": {"id": "c1", "name": "lookup", "args": {"q": "x"}},
                            "thoughtSignature": "sig"
                        }
                    ]
                },
                "finishReason": "STOP"
            }]
        }))
        .unwrap();

        let content = ProviderResponse::from(response).candidates.unwrap()[0]
            .content
            .clone()
            .unwrap();
        assert_eq!(content.role.as_deref(), Some("model"));
        let parts = content.parts.unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].text.as_deref(), Some("thinking..."));
        assert_eq!(parts[0].thought, Some(true));
        assert!(parts[1].text.is_none() && parts[1].function_call.is_none());
        let call = parts[2].function_call.as_ref().unwrap();
        assert_eq!(call.id.as_deref(), Some("c1"));
        assert_eq!(call.name, "lookup");
        assert_eq!(call.args, Some(json!({"q": "x"})));
        assert_eq!(parts[2].thought_signature.as_deref(), Some("sig"));
    }
}

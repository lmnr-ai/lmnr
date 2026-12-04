//! The agentic lite-LLM pipeline that generates an extraction regex from
//! sample input, plus the prompt it runs on.
//!
//! The model gets two tools: `try_extraction_regex` probes a candidate
//! pattern (we apply it to the ORIGINAL sample input and return the final
//! user-visible result), `submit_extraction_regex` ends the pipeline. The
//! model may probe as many times as it wants within the call budget.

use std::sync::Arc;

use backon::Retryable;
use tracing::Instrument;
use uuid::Uuid;

use super::regex::{ApplyRegexResult, apply_regex, apply_result_to_json};
use super::self_tracing::{self, SpanBuilder, SpanScope};
use crate::llm::models::{
    ProviderContent, ProviderFunctionDeclaration, ProviderFunctionResponse,
    ProviderGenerationConfig, ProviderPart, ProviderRequest, ProviderResponse,
    ProviderThinkingConfig, ProviderThinkingLevel, ProviderTool,
};
use crate::llm::{
    LlmClient, LlmFeature, LlmRoute, ModelProvider, request_to_span_input, request_to_tools_attr,
};
use crate::utils::retry;

const REGEX_LLM_TIMEOUT_SECS: u64 = 120;
/// Initial backoff before the first LLM retry (grows exponentially).
const LLM_RETRY_INITIAL_BACKOFF_SECS: u64 = 2;
/// Backstop on transient-failure retries per LLM call. Only a backstop: its
/// sleeps sum past `LLM_RETRY_MAX_ELAPSED_SECS`, which is the real bound.
const LLM_RETRY_MAX_RETRIES: usize = 20;
/// Stop retrying transient LLM failures once this much wall-clock time
/// has elapsed (the attempts themselves included). `backon` bounds attempts
/// rather than elapsed time, so this ceiling needs its own timeout.
const LLM_RETRY_MAX_ELAPSED_SECS: u64 = 300;
/// Total LLM-call budget per pipeline (initial call + probe round-trips).
/// The prompt tells the model probing is unlimited; this cap only bounds
/// a runaway loop — hitting it is [`GenerationVerdict::Exhausted`].
const MAX_LLM_CALLS: usize = 6;
/// Per-call output budget. Thinking tokens count against it (adaptive
/// thinking on Sonnet shares the cap), so it must be generous: at 1024 the
/// model's turn routinely truncated mid-thinking or mid-tool-call, mangling
/// submit args and burning the whole call budget on nudge cycles.
const MAX_OUTPUT_TOKENS: i32 = 16384;

const TRY_TOOL_NAME: &str = "try_extraction_regex";
const SUBMIT_TOOL_NAME: &str = "submit_extraction_regex";

/// Self-tracing span name for this pipeline's provider calls. Must be one of the
/// literals `self_tracing::SpanBuilder::llm` matches on.
const GENERATE_SPAN_NAME: &str = "generate_extraction_regex";

/// How a generation pipeline ended.
pub enum GenerationVerdict {
    /// Accepted submit: a pattern that extracts non-empty text from the
    /// sample.
    Pattern(String),
    /// The call budget ran out without an accepted submit. The model
    /// never delivered a usable pattern, so the caller falls back to the
    /// passthrough regex.
    Exhausted,
}

const REGEX_GENERATION_SYSTEM_PROMPT: &str = r#"# Task

You are shown ONE message that was sent as input to an AI agent. Write a regex that extracts the instruction the agent was asked to carry out and discards everything the harness injected around it.

# The template model

Messages like this one are produced by templates. A harness takes an instruction (written by a person, a parent agent, a ticket, a bot) and assembles the final message by inserting it — together with injected material such as environment info, file contents, tool inventories, reminders, and metadata — into a fixed layout.

Every piece of the message is one of two kinds of text:
- STATIC text comes from the template and recurs verbatim in every message built from it: section delimiters, tag names, labels, headers, boilerplate sentences.
- VARIABLE text differs per message: the instruction itself, and the injected data.

Your regex will be cached and re-applied to future messages from the same template. Those messages share the static text but carry entirely different variable text, so the pattern must anchor ONLY on static text and capture the instruction. Anchoring on any of this message's variable text (its specific words, names, data) makes the pattern fail or mis-extract on the very next message.

# Two kinds of variable text — only one of them is the instruction

VARIABLE text itself splits into two kinds that are easy to conflate, because both change from message to message:
- The user's own words: what the requester actually typed or asked — the instruction itself, or content they explicitly provided for the agent to work on (a pasted document, quoted text, embedded data they want processed). This is what you must capture.
- Injected DYNAMIC STATE: harness-supplied data that also varies per message but was never authored by the requester — a live current-state summary, a snapshot of some external system, tool output, "current page contents," "current cart," a data dump the harness attached for the agent's situational awareness. This changes per message just like the instruction does, but it is scaffolding, not instruction — strip it the same as any static boilerplate, even though it isn't static.

Do not use "changes per message" as a proxy for "is the instruction" — that test only tells you a span is VARIABLE, not which kind. Ask instead: did the requester write or provide this themselves as part of what they want done, or did the harness attach it as background/context the agent might need? A "current state" or "current context" block that the requester never saw or authored is dynamic scaffolding, however large or specific it looks, and belongs with the discarded material — not the extracted instruction.

# What scaffolding looks like

Injected blocks are delimited in whatever syntax the harness happened to pick, and the syntax itself carries no meaning. XML-like tags, delimiter lines ("=== ENVIRONMENT ==="), markdown headings, ALL-CAPS labels, bracketed section headers, and JSON envelopes all play the same role. Classify every marker by its FUNCTION — does it delimit injected material, or the instruction? — never by its syntax.

Beware markup living INSIDE variable text: HTML or markdown inside a quoted PR body, bot comment, or pasted document is part of the instruction's content, not scaffolding, even when it looks tag-like. HTML comments (<!-- … -->) are never anchors. The instruction's source is irrelevant — if a block is not harness-injected, it is the instruction.

The message may carry "== lmnr_part_separator ==" lines separating sibling message parts. They are present when your regex runs and are stripped from the captured text afterwards.

# Procedure

1. Segment the message: which blocks are harness-injected, and which block is the instruction — the request, question, or task description someone actually wrote for this specific message?
2. Pick anchor material: the static text nearest the instruction on each side. Confirm each anchor would appear unchanged in a different message from this harness; if it is this message's content, it cannot anchor.
3. Write the pattern with exactly one capture group around the instruction. Recurring layouts:
   - Scaffolding first, instruction last → (?s).*STATIC_END\s*(.*) — the leading greedy .* is mandatory: it anchors on the LAST occurrence of STATIC_END, not the first.
   - Instruction first, scaffolding after → (?s)^(.*?)STATIC_START — the ^ plus LAZY (.*?) are mandatory: they anchor on the FIRST occurrence of STATIC_START. Only valid when the message does not begin with scaffolding.
   - Instruction inside its own envelope → (?s)ENVELOPE_START\s*(.*?)\s*ENVELOPE_END.
   - No scaffolding, or no reliable static anchor → (?s)(.*) — passthrough. When unsure, prefer passthrough: capturing too much is recoverable, silently dropping the instruction is not.
   The message was sent to an agent, so it carries an instruction — a pattern that captures nothing is always wrong. If the message looks like pure scaffolding, the instruction is hiding inside one of the blocks: find it, or fall back to passthrough.
4. Narrow when the structure supports it: if the instruction region is itself structured (say, a JSON object where one field is the task), capture just that field, anchoring on its static field name.
5. Before concluding there is no anchor, actively look for one — scan for labels immediately before or after the instruction (a heading, a colon-terminated label like "Content to summarize:" or "Original:", a wrapper tag, a delimiter line), even in long or noisy messages where scaffolding is spread out or the instruction sits deep inside the text. A long message is not evidence that no anchor exists; it is a reason to look more carefully, since scaffolding-to-instruction ratio does not correlate with anchor presence.
   - If you found a plausible anchor: probe it with try_extraction_regex before submitting.
   - If, after that active search, you are still submitting the passthrough (?s)(.*): probe it with try_extraction_regex first to confirm the full message is genuinely all you can rely on — a passthrough submitted without ever calling try_extraction_regex is never acceptable.
   - The only submission allowed without a prior probe is a non-passthrough pattern anchored on a single, unambiguous, unmistakable wrapper (e.g. one pair of instruction tags with no other plausible reading) where probing would be pure formality.
6. Finish with submit_extraction_regex — submitting is the only way to finish. The submitted pattern must extract non-empty text from this message; when no reliable pattern can be produced, submit the passthrough.

# Tools

- try_extraction_regex: probes a candidate pattern. It is applied to the ORIGINAL message (full text, separator lines included) and you get back the FINAL user-visible result: capture group 1 with the "== lmnr_part_separator ==" lines already stripped and the parts re-joined. Judge it as the end product and do not expect the separator lines in it. Every pattern — probed or submitted — always runs against the original message; never write a pattern against a probe's result text.
- submit_extraction_regex: submits the final pattern (starts with "(?s)", no surrounding quotes) and ends the pipeline. You may probe as many times as you want first. A submitted pattern that does not extract non-empty text from this message is rejected and returned to you — probe, fix the pattern, and submit again.

# Rules

- Exactly one capture group. Always prefix with (?s).
- Anchor text must appear VERBATIM in the message. Never invent markers and never copy marker names from these instructions.
- Never nest quantifiers (no (a+)+-style patterns).
- The pattern must match this message — and, because it anchors only on static text, every future message from the same template."#;

/// Agentic LLM pipeline generating one extraction regex from a single
/// sample input: the model probes candidate patterns with
/// `try_extraction_regex` (applied here, result returned to it) and
/// finishes with `submit_extraction_regex`. Errors only when a call
/// exhausts its transient-retry budget (timeout / provider error) — each
/// call is retried with exponential backoff (up to
/// [`LLM_RETRY_MAX_ELAPSED_SECS`] elapsed) first. Recoverable slips — a
/// response with no tool call, or a submitted pattern that doesn't
/// extract non-empty text from the sample (empty string, no compile, no
/// match, empty capture) — are pushed back to the model (a nudge / a
/// rejection tool response) and retried within the call budget. The only
/// non-error terminal outcomes are an accepted pattern
/// ([`GenerationVerdict::Pattern`]) and an exhausted budget
/// ([`GenerationVerdict::Exhausted`]).
pub async fn generate_extraction_regex(
    llm_client: &Arc<LlmClient>,
    sample_input: &str,
    scope: &SpanScope,
) -> anyhow::Result<GenerationVerdict> {
    let mut contents = vec![ProviderContent {
        role: Some("user".to_string()),
        parts: Some(vec![ProviderPart {
            text: Some(sample_input.to_string()),
            ..Default::default()
        }]),
    }];

    for _ in 0..MAX_LLM_CALLS {
        let request = build_request(contents.clone(), scope.source_project_id);
        let response = call_llm(llm_client, &request, scope, GENERATE_SPAN_NAME).await?;

        let model_content = response
            .candidates
            .as_ref()
            .and_then(|c| c.first())
            .and_then(|c| c.content.as_ref());
        let parts: &[ProviderPart] = model_content
            .and_then(|c| c.parts.as_deref())
            .unwrap_or_default();

        // An ACCEPTED submit ends the pipeline even when probe calls ride
        // the same response — the model already committed to a final
        // answer. Accepted means exactly one thing: a pattern whose
        // application to the sample yields `Extracted` (non-empty capture).
        // Everything else — an empty string, a missing/unparseable `regex`
        // arg (truncated or mangled tool call), a pattern that doesn't
        // compile or match, or one whose capture is empty (`(?s)()`-style
        // "no user task" verdicts) — falls through to the rejection path
        // below and the model gets another attempt within the call budget.
        // The message was sent to an agent, so it virtually always carries
        // an instruction; a capture-nothing verdict is almost never right.
        for part in parts {
            if let Some(fc) = &part.function_call
                && fc.name == SUBMIT_TOOL_NAME
            {
                let submitted = fc
                    .args
                    .as_ref()
                    .and_then(|a| a.get("regex"))
                    .and_then(|v| v.as_str())
                    .map(str::trim);
                if let Some(pattern) = submitted
                    && matches!(
                        apply_regex(pattern, sample_input),
                        ApplyRegexResult::Extracted(_)
                    )
                {
                    return Ok(GenerationVerdict::Pattern(pattern.to_string()));
                }
            }
        }

        // No accepted submit: answer EVERY tool call in the turn (providers
        // require a response per call) — probes get probe results, rejected
        // submits get a correction the model can act on.
        let mut tool_responses: Vec<ProviderPart> = Vec::new();
        for part in parts {
            let Some(fc) = &part.function_call else {
                continue;
            };
            let response = match fc.name.as_str() {
                TRY_TOOL_NAME => {
                    let pattern = fc
                        .args
                        .as_ref()
                        .and_then(|a| a.get("regex"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    // Always against the ORIGINAL sample input — the prompt
                    // promises probes never chain off each other's results.
                    probe_extraction_regex(pattern, sample_input, scope)
                }
                SUBMIT_TOOL_NAME => {
                    let pattern = fc
                        .args
                        .as_ref()
                        .and_then(|a| a.get("regex"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("");
                    reject_submission(pattern, sample_input)
                }
                other => serde_json::json!({
                    "result": "error",
                    "detail": format!(
                        "unknown tool `{other}`; the only tools are \
                         try_extraction_regex and submit_extraction_regex"
                    ),
                }),
            };
            tool_responses.push(ProviderPart {
                function_response: Some(ProviderFunctionResponse {
                    id: fc.id.clone(),
                    name: fc.name.clone(),
                    response,
                }),
                ..Default::default()
            });
        }

        // Append the model turn VERBATIM (keeps thoughts / signatures the
        // provider needs echoed back), then this turn's tool responses —
        // or, when the model produced no tool call at all, a plain-text
        // nudge. Either way the loop continues: only an accepted submit,
        // an explicit empty-string submit, or budget exhaustion ends it.
        contents.push(model_content.cloned().unwrap_or(ProviderContent {
            role: Some("model".to_string()),
            parts: None,
        }));
        contents.push(ProviderContent {
            role: Some("user".to_string()),
            parts: Some(if tool_responses.is_empty() {
                vec![ProviderPart {
                    text: Some(
                        "Respond with a tool call: probe a candidate pattern with \
                         try_extraction_regex, or finish with submit_extraction_regex. \
                         The submitted pattern must extract non-empty text from the \
                         message; when no reliable pattern can be produced, submit the \
                         passthrough (?s)(.*)."
                            .to_string(),
                    ),
                    ..Default::default()
                }]
            } else {
                tool_responses
            }),
        });
    }

    log::warn!(
        "user-task: regex generation exhausted its {MAX_LLM_CALLS}-call budget without a submit"
    );
    Ok(GenerationVerdict::Exhausted)
}

/// Rejection tool response for a submit that wasn't accepted, telling
/// the model exactly why so its next attempt can fix the right thing.
fn reject_submission(pattern: &str, sample_input: &str) -> serde_json::Value {
    let detail = if pattern.is_empty() {
        "the `regex` argument is missing or empty; an empty submit is never accepted — \
         the message was sent to an agent, so it carries an instruction; probe with \
         try_extraction_regex, then submit a pattern that extracts it (or the \
         passthrough (?s)(.*) when no reliable anchor exists)"
    } else {
        match apply_regex(pattern, sample_input) {
            ApplyRegexResult::NoUserRequest => {
                "the submitted pattern matches but capture group 1 is empty/whitespace-only; \
                 a pattern that captures nothing is never accepted — the message was sent \
                 to an agent, so it carries an instruction; find it, or submit the \
                 passthrough (?s)(.*)"
            }
            _ => {
                "the submitted pattern does not match the message (no match, invalid \
                 pattern, or no capture group 1), so it was not accepted; probe with \
                 try_extraction_regex, then submit a pattern that extracts non-empty text"
            }
        }
    };
    serde_json::json!({ "result": "rejected", "detail": detail })
}

/// Apply a probed pattern to the original sample input and package the
/// FINAL user-visible outcome for the model, tracing the application as
/// a tool span. The extracted text is signpost-stripped exactly like the
/// stored metadata, so the model judges the end product.
fn probe_extraction_regex(
    pattern: &str,
    sample_input: &str,
    scope: &SpanScope,
) -> serde_json::Value {
    let span = SpanBuilder::tool(scope, TRY_TOOL_NAME)
        .input(&serde_json::json!({ "regex": pattern }))
        .build();
    let result = apply_regex(pattern, sample_input);
    let response = apply_result_to_json(&result);
    self_tracing::set_output(&span, &response);
    response
}

fn build_request(contents: Vec<ProviderContent>, project_id: Uuid) -> ProviderRequest {
    ProviderRequest {
        contents,
        system_instruction: Some(ProviderContent {
            role: None,
            parts: Some(vec![ProviderPart {
                text: Some(REGEX_GENERATION_SYSTEM_PROMPT.to_string()),
                ..Default::default()
            }]),
        }),
        tools: Some(vec![ProviderTool {
            function_declarations: vec![
                ProviderFunctionDeclaration {
                    name: TRY_TOOL_NAME.to_string(),
                    description: "Probe a candidate regex: it is applied to the ORIGINAL input and the final user-visible extraction result is returned. Call as many times as needed before submitting.".to_string(),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "regex": {
                                "type": "string",
                                "description": "A regex pattern starting with (?s) with exactly one capture group."
                            }
                        },
                        "required": ["regex"]
                    }),
                },
                ProviderFunctionDeclaration {
                    name: SUBMIT_TOOL_NAME.to_string(),
                    description: "Submit the chosen regex pattern and end the pipeline. The pattern must extract non-empty text from the message.".to_string(),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "regex": {
                                "type": "string",
                                "description": "A regex pattern starting with (?s) with exactly one capture group."
                            }
                        },
                        "required": ["regex"]
                    }),
                },
            ],
        }]),
        generation_config: Some(ProviderGenerationConfig {
            temperature: Some(1.0),
            max_output_tokens: Some(MAX_OUTPUT_TOKENS),
            thinking_config: Some(ProviderThinkingConfig {
                include_thoughts: Some(true),
                thinking_level: Some(ProviderThinkingLevel::Medium),
            }),
            ..Default::default()
        }),
        service_tier: None,
        affinity_key: None,
        route: LlmRoute::feature(
            LlmFeature::InputExtractionRegexGeneration,
            Some(project_id),
        ),
    }
}

/// A failed provider call: the message plus whether the failure is worth
/// retrying (timeouts and retryable provider errors are; config errors
/// and non-retryable API errors are not).
struct LlmCallError {
    message: String,
    retryable: bool,
}

/// One LLM call with conventional exponential-backoff retries for
/// transient failures (`backon`, like the worker connect loop).
/// Each attempt is its own traced provider call, named `span_name` (which must
/// be one of the literals `self_tracing::SpanBuilder::llm` knows — tracing span
/// names can't be dynamic). Errors only when the retry window is exhausted or
/// the failure is non-retryable.
pub(super) async fn call_llm(
    llm_client: &Arc<LlmClient>,
    request: &ProviderRequest,
    scope: &SpanScope,
    span_name: &str,
) -> anyhow::Result<ProviderResponse> {
    let backoff = retry::bounded_attempts(
        std::time::Duration::from_secs(LLM_RETRY_INITIAL_BACKOFF_SECS),
        std::time::Duration::from_secs(60),
        LLM_RETRY_MAX_RETRIES,
    );

    let breaker = llm_client.breaker(&llm_client.resolve_model_provider(request).await.provider);
    let retried = (|| {
        retry::through_breaker(
            &breaker,
            call_llm_once(llm_client, request, scope, span_name),
            |e| e.retryable,
            || LlmCallError {
                message: "LLM provider circuit breaker is open".to_string(),
                retryable: false,
            },
        )
    })
    .retry(backoff)
    .when(|e| e.retryable)
    .notify(|e, _| log::warn!("user-task: LLM call failed, will retry: {}", e.message));

    tokio::time::timeout(
        std::time::Duration::from_secs(LLM_RETRY_MAX_ELAPSED_SECS),
        retried,
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!("LLM call exceeded the {LLM_RETRY_MAX_ELAPSED_SECS}s retry window")
    })?
    .map_err(|e| anyhow::anyhow!(e.message))
}

/// One traced provider call with a timeout.
async fn call_llm_once(
    llm_client: &Arc<LlmClient>,
    request: &ProviderRequest,
    scope: &SpanScope,
    span_name: &str,
) -> Result<ProviderResponse, LlmCallError> {
    // Build the span before the call — spans can't be backdated, so a
    // span built after the call returns would record ~zero duration.
    let ModelProvider { model, provider } = llm_client.resolve_model_provider(request).await;
    let span_input = request_to_span_input(request);
    let span_tools = request_to_tools_attr(request);
    let span = SpanBuilder::llm(scope, span_name)
        .input(&span_input)
        .model(&provider, &model)
        .tools(span_tools.as_ref())
        .build();

    let call = llm_client.generate_content(request);
    let timed = tokio::time::timeout(std::time::Duration::from_secs(REGEX_LLM_TIMEOUT_SECS), call);
    let result = timed.instrument(span.clone()).await;

    let (response, error) = match result {
        Ok(Ok(response)) => (Some(response), None),
        Ok(Err(e)) => (
            None,
            Some(LlmCallError {
                message: format!("regex generation failed: {e}"),
                retryable: e.is_retryable(),
            }),
        ),
        Err(_) => (
            None,
            Some(LlmCallError {
                message: format!("regex generation timed out after {REGEX_LLM_TIMEOUT_SECS}s"),
                retryable: true,
            }),
        ),
    };

    if let Some(response) = response.as_ref() {
        self_tracing::set_output(&span, &serde_json::json!(response.candidates));
        let usage = response.usage_metadata.as_ref();
        self_tracing::set_usage(
            &span,
            usage.and_then(|u| u.prompt_token_count),
            usage.and_then(|u| u.cache_read_input_tokens),
            usage.and_then(|u| u.candidates_token_count),
        );
    }
    if let Some(error) = error.as_ref() {
        self_tracing::record_error(&span, error.message.clone());
    }

    match (response, error) {
        (Some(response), _) => Ok(response),
        (None, Some(error)) => Err(error),
        (None, None) => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::llm::ProviderClient;
    use crate::llm::mock::{GenerateFailureMode, MockProviderClient};

    fn mock_llm_client(mock: MockProviderClient) -> Arc<LlmClient> {
        Arc::new(LlmClient::from_provider("mock", ProviderClient::Mock(mock)))
    }

    fn test_scope() -> SpanScope {
        SpanScope::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            super::super::self_tracing::RunKind::LegacyFingerprint,
        )
    }

    // ---- call_llm retries ---------------------------------------------------

    #[tokio::test(start_paused = true)]
    async fn call_llm_retries_transient_failures_until_success() {
        let mock = MockProviderClient::with_generate_failure(2, GenerateFailureMode::Retryable429);
        let counter = mock.clone();
        let client = mock_llm_client(mock);
        let request = build_request(vec![], Uuid::new_v4());

        let result = call_llm(&client, &request, &test_scope(), GENERATE_SPAN_NAME).await;
        assert!(result.is_ok());
        assert_eq!(counter.generate_call_count(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn call_llm_does_not_retry_non_retryable_failures() {
        let mock = MockProviderClient::with_generate_failure(
            usize::MAX,
            GenerateFailureMode::NonRetryable,
        );
        let counter = mock.clone();
        let client = mock_llm_client(mock);
        let request = build_request(vec![], Uuid::new_v4());

        let result = call_llm(&client, &request, &test_scope(), GENERATE_SPAN_NAME).await;
        assert!(result.is_err());
        assert_eq!(counter.generate_call_count(), 1);
    }

    /// A provider that fails forever must not retry forever: the input-extraction
    /// worker holds a run lock while this call is outstanding. `backoff`'s budget
    /// ran on the real clock, so this was previously untestable.
    #[tokio::test(start_paused = true)]
    async fn call_llm_gives_up_on_a_provider_that_fails_forever() {
        let mock = MockProviderClient::with_generate_failure(
            usize::MAX,
            GenerateFailureMode::Retryable429,
        );
        let counter = mock.clone();
        let client = mock_llm_client(mock);
        let request = build_request(vec![], Uuid::new_v4());

        let started = tokio::time::Instant::now();
        let result = call_llm(&client, &request, &test_scope(), GENERATE_SPAN_NAME).await;

        assert!(result.is_err());
        assert!(counter.generate_call_count() > 1, "the failure was retried");
        assert!(
            counter.generate_call_count() <= LLM_RETRY_MAX_RETRIES + 1,
            "the attempt backstop was exceeded"
        );
        assert!(
            started.elapsed() <= std::time::Duration::from_secs(LLM_RETRY_MAX_ELAPSED_SECS),
            "the retry window is the binding bound and must be honoured"
        );
    }

    /// Once a provider has failed enough attempts, the next extraction fails
    /// fast instead of spending its own full retry window on it.
    #[tokio::test(start_paused = true)]
    async fn call_llm_fails_fast_once_the_provider_breaker_opens() {
        let mock = MockProviderClient::with_generate_failure(
            usize::MAX,
            GenerateFailureMode::Retryable429,
        );
        let counter = mock.clone();
        let client = mock_llm_client(mock);
        let request = build_request(vec![], Uuid::new_v4());

        assert!(
            call_llm(&client, &request, &test_scope(), GENERATE_SPAN_NAME)
                .await
                .is_err()
        );
        let calls_after_first = counter.generate_call_count();

        let started = tokio::time::Instant::now();
        assert!(
            call_llm(&client, &request, &test_scope(), GENERATE_SPAN_NAME)
                .await
                .is_err()
        );
        assert_eq!(counter.generate_call_count(), calls_after_first);
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    }

    // ---- reject_submission --------------------------------------------------

    fn rejection_detail(pattern: &str, sample: &str) -> String {
        let response = reject_submission(pattern, sample);
        assert_eq!(response["result"], "rejected");
        response["detail"].as_str().unwrap().to_string()
    }

    #[test]
    fn reject_submission_explains_empty_submit() {
        let detail = rejection_detail("", "some message");
        assert!(detail.contains("missing or empty"));
        assert!(detail.contains("(?s)(.*)"));
    }

    #[test]
    fn reject_submission_explains_empty_capture() {
        // Matches, but capture group 1 is empty — the old "no user task"
        // verdict, no longer accepted.
        let detail = rejection_detail(r"(?s)()", "some message");
        assert!(detail.contains("captures nothing"));
        assert!(detail.contains("(?s)(.*)"));
    }

    #[test]
    fn reject_submission_explains_no_match() {
        let detail = rejection_detail(r"(?s)<nope>(.*)", "some message");
        assert!(detail.contains("does not match"));
    }
}

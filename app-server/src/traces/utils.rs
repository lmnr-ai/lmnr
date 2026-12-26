use std::sync::{Arc, LazyLock};

use base64::{Engine, engine::general_purpose::STANDARD};
use indexmap::IndexMap;
use regex::Regex;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::opentelemetry_proto::opentelemetry_proto_common_v1;

use crate::{
    cache::Cache,
    db::{DB, spans::Span},
    language_model::costs::{
        ModelInfo, SpanCostInput, calculate_span_cost, get_model_costs_for_project,
    },
    traces::prompt_hash::{extract_system_message, structural_skeleton_hash},
};

use super::span_attributes::{
    ANTHROPIC_REQUEST_SERVICE_TIER, ANTHROPIC_RESPONSE_SERVICE_TIER, GEN_AI_REQUEST_BATCH,
    GEN_AI_REQUEST_SERVICE_TIER, GEN_AI_RESPONSE_SERVICE_TIER, GEN_AI_USAGE_AUDIO_INPUT_TOKENS,
    GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS, GEN_AI_USAGE_CACHE_CREATION_EPHEMERAL_1H_TOKENS,
    GEN_AI_USAGE_CACHE_CREATION_EPHEMERAL_5M_TOKENS, GEN_AI_USAGE_REASONING_TOKENS,
    OPENAI_REQUEST_SERVICE_TIER, OPENAI_RESPONSE_SERVICE_TIER, SPAN_PROMPT_HASH,
};
use super::spans::{SpanAttributes, SpanUsage};

static SKIP_SPAN_NAME_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Runnable[A-Z][A-Za-z]*(?:<[A-Za-z_,]+>)*\.task$").unwrap());

/// Calculate token/cost usage for an LLM span from its `gen_ai.usage.*` attributes.
///
/// **Consumer-side only.** Resolving the model's prices is a DB lookup (`model_costs` plus the
/// project's overrides), far too heavy for the ingest path — anything that needs raw token
/// counts before the queue reads them off [`SpanAttributes`] directly instead.
///
/// Call this only for LLM spans. A non-LLM span may still carry stray `gen_ai.usage.*`
/// attributes (some auto-instrumentations set them on Default/Tool spans); counting those
/// would inflate the per-span token/cost columns and the trace totals (LAM-1873), so the
/// caller uses `SpanUsage::default()` (all zeros) for non-LLM spans instead.
pub async fn get_llm_usage_for_span(
    // mut because input and output tokens are updated to new convention
    attributes: &mut SpanAttributes,
    db: Arc<DB>,
    cache: Arc<Cache>,
    project_id: &Uuid,
) -> SpanUsage {
    let input_tokens = attributes.input_tokens();
    let output_tokens = attributes.output_tokens();
    let total_tokens = input_tokens.total() + output_tokens;
    let cache_read_input_tokens = input_tokens.cache_read_tokens;
    let cache_creation_input_tokens = input_tokens.cache_write_tokens;
    let reasoning_tokens = attributes
        .int_attr(GEN_AI_USAGE_REASONING_TOKENS)
        .unwrap_or(0);

    let input_cost = attributes.input_cost();
    let output_cost = attributes.output_cost();
    let total_cost = attributes.total_cost();
    let response_model = attributes.response_model();
    let request_model = attributes.request_model();
    let mut model_name = response_model.clone().or(request_model.clone());
    let mut provider_name = attributes.provider_name();

    // Store the original model and provider names for project custom model pricing lookup
    let (orig_model_name, orig_provider_name) = (model_name.clone(), provider_name.clone());

    // Transform the model name and provider names for universal model pricing lookup
    (model_name, provider_name) = tranform_model_and_provider(model_name, provider_name);

    if input_cost.is_some_and(|c| c > 0.0)
        || output_cost.is_some_and(|c| c > 0.0)
        || total_cost.is_some_and(|c| c > 0.0)
    {
        return SpanUsage {
            input_tokens: input_tokens.total(),
            output_tokens,
            total_tokens,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            reasoning_tokens,
            input_cost: input_cost.unwrap_or(0.0),
            output_cost: output_cost.unwrap_or(0.0),
            total_cost: total_cost
                .unwrap_or(input_cost.unwrap_or(0.0) + output_cost.unwrap_or(0.0)),
            response_model: response_model.clone(),
            request_model: request_model.clone(),
            provider_name,
        };
    }

    let mut input_cost = input_cost.unwrap_or(0.0);
    let mut output_cost = output_cost.unwrap_or(0.0);
    let mut total_cost = total_cost.unwrap_or(input_cost + output_cost);

    if let Some(model) = model_name.as_deref() {
        let model_info = ModelInfo::extract(model, provider_name.as_deref());

        if let Some(model_costs) = get_model_costs_for_project(
            db.clone(),
            cache.clone(),
            &model_info,
            project_id,
            orig_provider_name.as_deref().unwrap_or(""),
            attributes.legacy_provider_name().as_deref(),
            orig_model_name.as_deref().unwrap_or(""),
        )
        .await
        {
            let span_cost_input: SpanCostInput =
                build_span_cost_input(attributes, &input_tokens, output_tokens);
            let cost_entry = calculate_span_cost(&model_costs, &span_cost_input);
            input_cost = cost_entry.input_cost;
            output_cost = cost_entry.output_cost;
            total_cost = input_cost + output_cost;
        }
    } else if let Some(provider) = provider_name.as_deref() {
        // Span has a provider but no model name.
        if total_tokens > 0 {
            log::warn!(
                "LLM span has tokens but no model name. Cost cannot be calculated. Provider: [{}].",
                provider,
            );
        }
    }

    SpanUsage {
        input_tokens: input_tokens.total(),
        output_tokens,
        total_tokens,
        cache_read_input_tokens,
        cache_creation_input_tokens,
        reasoning_tokens,
        input_cost,
        output_cost,
        total_cost,
        response_model,
        request_model,
        provider_name,
    }
}

/// Build SpanCostInput from span attributes
fn build_span_cost_input(
    attributes: &SpanAttributes,
    input_tokens: &super::spans::InputTokens,
    output_tokens: i64,
) -> SpanCostInput {
    let audio_input_tokens = attributes
        .int_attr(GEN_AI_USAGE_AUDIO_INPUT_TOKENS)
        .unwrap_or(0);
    let audio_output_tokens = attributes
        .int_attr(GEN_AI_USAGE_AUDIO_OUTPUT_TOKENS)
        .unwrap_or(0);
    let reasoning_tokens = attributes
        .int_attr(GEN_AI_USAGE_REASONING_TOKENS)
        .unwrap_or(0);
    let cache_creation_5m_tokens = attributes
        .int_attr(GEN_AI_USAGE_CACHE_CREATION_EPHEMERAL_5M_TOKENS)
        .unwrap_or(0);
    let cache_creation_1h_tokens = attributes
        .int_attr(GEN_AI_USAGE_CACHE_CREATION_EPHEMERAL_1H_TOKENS)
        .unwrap_or(0);

    let service_tier = attributes
        .string_attr(GEN_AI_RESPONSE_SERVICE_TIER)
        .or_else(|| attributes.string_attr(GEN_AI_REQUEST_SERVICE_TIER))
        .or_else(|| attributes.string_attr(OPENAI_RESPONSE_SERVICE_TIER))
        .or_else(|| attributes.string_attr(OPENAI_REQUEST_SERVICE_TIER))
        .or_else(|| attributes.string_attr(ANTHROPIC_RESPONSE_SERVICE_TIER))
        .or_else(|| attributes.string_attr(ANTHROPIC_REQUEST_SERVICE_TIER));

    let is_batch = attributes.bool_attr(GEN_AI_REQUEST_BATCH).unwrap_or(false);

    SpanCostInput {
        prompt_tokens: input_tokens.regular_input_tokens,
        completion_tokens: output_tokens,
        cache_read_tokens: input_tokens.cache_read_tokens,
        cache_creation_tokens: input_tokens.cache_write_tokens,
        cache_creation_5m_tokens,
        cache_creation_1h_tokens,
        audio_input_tokens,
        audio_output_tokens,
        reasoning_tokens,
        service_tier,
        is_batch,
    }
}

pub fn skip_span_name(name: &str) -> bool {
    SKIP_SPAN_NAME_REGEX.is_match(name)
}

fn is_top_span(span: &Span, attributes: &SpanAttributes) -> bool {
    let first_in_ids = span.span_id
        == attributes
            .ids_path()
            .unwrap_or_default()
            .first()
            .cloned()
            .unwrap_or_default()
            .parse::<Uuid>()
            .unwrap_or_default();

    let first_in_path = span.name
        == attributes
            .path()
            .unwrap_or_default()
            .first()
            .cloned()
            .unwrap_or_default();

    first_in_ids && first_in_path
}

pub fn prepare_span_for_recording(span: &mut Span, span_usage: &SpanUsage) {
    // Check if any event is an exception to set span error status
    if span.events.iter().any(|event| event.name == "exception") {
        span.status = Some("error".to_string());
    }

    if span.is_llm_span() {
        span.attributes.set_usage(&span_usage);
    }

    span.attributes.extend_span_path(&span.name);
    span.attributes.ids_path().map(|path| {
        // set the parent to the second last id in the path
        if path.len() > 1 {
            let parent_id = path
                .get(path.len() - 2)
                .and_then(|id| Uuid::parse_str(id).ok());
            if let Some(parent_id) = parent_id {
                span.parent_span_id = Some(parent_id);
            }
        }
    });

    if is_top_span(&span, &span.attributes) {
        span.parent_span_id = None;
    }

    // Skip if the producer already wrote the hash; legacy / bypass
    // ingest paths still rely on this fallback.
    if span.is_llm_span()
        && !span
            .attributes
            .raw_attributes
            .contains_key(SPAN_PROMPT_HASH)
    {
        if let Some(hash) = compute_prompt_hash(&span.input) {
            span.attributes
                .raw_attributes
                .insert(SPAN_PROMPT_HASH.to_string(), Value::String(hash));
        }
    }

    span.attributes.update_path();
}

fn compute_prompt_hash(input: &Option<Value>) -> Option<String> {
    let (system_text, _) = extract_system_message(input.as_ref()?)?;
    Some(structural_skeleton_hash(&system_text))
}

pub fn serialize_indexmap<T>(index_map: IndexMap<String, T>) -> Option<Value>
where
    T: serde::Serialize,
{
    index_map
        .into_iter()
        .map(|(key, value)| {
            Ok::<(String, Value), serde_json::Error>((key, serde_json::to_value(value)?))
        })
        .collect::<Result<serde_json::Map<String, Value>, _>>()
        .ok()
        .map(Value::Object)
}

pub fn convert_any_value_to_json_value(
    any_value: Option<opentelemetry_proto_common_v1::AnyValue>,
) -> Value {
    let Some(any_value) = any_value else {
        return Value::Null;
    };
    let Some(value) = any_value.value else {
        return Value::Null;
    };
    match value {
        opentelemetry_proto_common_v1::any_value::Value::StringValue(val) => {
            let mut val = val;

            // this is a workaround for cases when json.dumps equivalent is applied multiple times to the same value
            while let Ok(serde_json::Value::String(v)) =
                serde_json::from_str::<serde_json::Value>(&val)
            {
                val = v;
            }

            serde_json::Value::String(val)
        }
        opentelemetry_proto_common_v1::any_value::Value::BoolValue(val) => {
            serde_json::Value::Bool(val)
        }
        opentelemetry_proto_common_v1::any_value::Value::IntValue(val) => json!(val),
        opentelemetry_proto_common_v1::any_value::Value::DoubleValue(val) => json!(val),
        opentelemetry_proto_common_v1::any_value::Value::ArrayValue(val) => {
            let values: Vec<serde_json::Value> = val
                .values
                .into_iter()
                .map(|v| convert_any_value_to_json_value(Some(v)))
                .collect();
            json!(values)
        }
        opentelemetry_proto_common_v1::any_value::Value::KvlistValue(val) => {
            let map: serde_json::Map<String, serde_json::Value> = val
                .values
                .into_iter()
                .map(|kv| (kv.key, convert_any_value_to_json_value(kv.value)))
                .collect();
            json!(map)
        }
        // Non-UTF-8 bytes are base64-encoded, matching the OTLP/JSON encoding of `bytesValue`.
        opentelemetry_proto_common_v1::any_value::Value::BytesValue(val) => {
            match String::from_utf8(val) {
                Ok(s) => serde_json::from_str::<Value>(&s).unwrap_or(serde_json::Value::String(s)),
                Err(e) => serde_json::Value::String(STANDARD.encode(e.into_bytes())),
            }
        }
    }
}

/// Custom logic to transform model/provider not covered by main flow
fn tranform_model_and_provider(
    model_name: Option<String>,
    provider_name: Option<String>,
) -> (Option<String>, Option<String>) {
    match provider_name.as_deref() {
        // Old versions of laminar sdk were removing provider prefix from model names when using openrouter.
        // Remove this logic when we stop supporting old versions of laminar sdk
        Some("openrouter") => {
            let new_model = model_name.map(|model| {
                const MODEL_PREFIX_TO_PROVIDER: &[(&[&str], &str)] = &[
                    (&["gpt-", "o1", "o3", "o4"], "openai"),
                    (&["claude-"], "anthropic"),
                    (&["gemini-", "gemma-"], "google"),
                    (&["llama-", "llama3"], "meta-llama"),
                    (
                        &[
                            "mistral-",
                            "mixtral-",
                            "codestral-",
                            "devstral-",
                            "pixtral-",
                            "voxtral-",
                            "magistral-",
                            "ministral-",
                        ],
                        "mistralai",
                    ),
                    (&["deepseek-"], "deepseek"),
                    (&["grok-"], "x-ai"),
                    (&["command-"], "cohere"),
                    (&["sonar-", "r1-1776"], "perplexity"),
                    (&["qwen-", "qwq-"], "qwen"),
                    (&["phi-"], "microsoft"),
                    (&["nemotron-"], "nvidia"),
                    (&["kimi-"], "moonshot"),
                ];

                match MODEL_PREFIX_TO_PROVIDER
                    .iter()
                    .find(|(prefixes, _)| prefixes.iter().any(|p| model.starts_with(p)))
                {
                    Some((_, provider)) => format!("{provider}/{model}"),
                    None => model,
                }
            });
            (new_model, provider_name)
        }
        // LiteLLM stores "gateway" as "vercel_ai_gateway"
        Some("gateway") => (model_name, Some("vercel_ai_gateway".to_string())),
        _ => (model_name, provider_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::{CacheTrait, in_memory::InMemoryCache, keys::CUSTOM_MODEL_COSTS_CACHE_KEY};
    use crate::language_model::costs::ModelCosts;
    use crate::opentelemetry_proto::opentelemetry_proto_common_v1::{AnyValue, any_value};
    use crate::traces::span_attributes::{
        GEN_AI_INPUT_TOKENS, GEN_AI_PROVIDER_NAME, GEN_AI_REQUEST_MODEL, GEN_AI_SYSTEM,
    };

    /// Input cost of a one-token span whose custom prices, by provider, are `custom`. Lookups are
    /// served from the cache, where every other custom price is stored as "not found".
    async fn price(
        provider_attrs: &[(&str, &str)],
        custom: &[(&str, f64)],
        universal: Option<f64>,
    ) -> f64 {
        let project_id = Uuid::new_v4();
        let cache = Arc::new(Cache::InMemory(InMemoryCache::new(None)));
        let costs = |price: f64| ModelCosts(json!({"input_cost_per_token": price}));
        let mut attributes = SpanAttributes::new(
            [
                (GEN_AI_REQUEST_MODEL, json!("m")),
                (GEN_AI_INPUT_TOKENS, json!(1)),
            ]
            .into_iter()
            .chain(provider_attrs.iter().map(|(k, v)| (*k, json!(v))))
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
        );

        let provider = attributes.provider_name();
        let mut entries: Vec<(String, Option<ModelCosts>)> = [
            Some(provider.clone().unwrap_or_default()),
            attributes.legacy_provider_name(),
        ]
        .into_iter()
        .flatten()
        .map(|p| (p, None))
        .collect();
        entries.extend(custom.iter().map(|(p, c)| (p.to_string(), Some(costs(*c)))));
        let mut entries: Vec<_> = entries
            .into_iter()
            .map(|(p, c)| {
                (
                    format!("{CUSTOM_MODEL_COSTS_CACHE_KEY}:{project_id}:{p}:m"),
                    c,
                )
            })
            .collect();
        let universal_key = ModelInfo::extract("m", provider.as_deref()).cache_key();
        entries.push((universal_key, universal.map(costs)));
        for (key, entry) in entries {
            cache.insert(&key, entry).await.unwrap();
        }

        let pool = sqlx::PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        get_llm_usage_for_span(&mut attributes, Arc::new(DB { pool }), cache, &project_id)
            .await
            .input_cost
    }

    #[tokio::test]
    async fn custom_prices_saved_under_the_legacy_provider_still_apply() {
        for (system, custom, expected) in [
            // The mapped name wins, then the legacy one, then the universal price.
            ("aws.bedrock", &[("aws", 1.0)][..], 1.0),
            ("aws.bedrock", &[("bedrock", 2.0)], 2.0),
            ("aws.bedrock", &[("aws", 1.0), ("bedrock", 2.0)], 2.0),
            ("aws.bedrock", &[], 9.0),
            ("aws.bedrock", &[("openai", 1.0), ("", 1.0)], 9.0),
            ("AWS.Bedrock", &[("aws", 1.0)], 1.0),
            ("gcp.vertex_ai", &[("gcp", 1.0)], 1.0),
            ("mistral_ai", &[("mistral_ai", 1.0)], 1.0),
            ("x_ai", &[("x_ai", 1.0)], 1.0),
            ("az.ai.openai", &[("az", 1.0)], 1.0),
            ("az.ai.inference", &[("az", 1.0)], 1.0),
            ("azure.ai.inference", &[("azure", 1.0)], 1.0),
            // These resolve as they always did, so there is no legacy name to try.
            ("azure.ai.openai", &[("azure", 1.0)], 1.0),
            ("acme.llm", &[("acme", 1.0)], 1.0),
            ("bedrock", &[("aws", 1.0)], 9.0),
        ] {
            assert_eq!(
                price(&[(GEN_AI_SYSTEM, system)], custom, Some(9.0)).await,
                expected,
                "gen_ai.system = {system}, custom prices = {custom:?}"
            );
        }

        let bedrock = (GEN_AI_PROVIDER_NAME, "aws.bedrock");
        let custom = [("aws", 1.0), ("bedrock", 2.0)];
        // `gen_ai.provider.name` was always mapped, so an `aws` entry never applied to it.
        assert_eq!(price(&[bedrock], &custom[..1], Some(9.0)).await, 9.0);
        // `az.ai.*` was never mapped there, so prices saved under the full name still apply.
        for name in ["az.ai.openai", "az.ai.inference"] {
            let custom = [(name, 1.0), ("azure", 2.0), ("azure_ai", 3.0)];
            let attrs = [(GEN_AI_PROVIDER_NAME, name)];
            assert_eq!(price(&attrs, &custom, Some(9.0)).await, 1.0, "{name}");
        }
        // `gen_ai.system` wins when both are set.
        let both = [(GEN_AI_SYSTEM, "openai"), bedrock];
        assert_eq!(price(&both, &custom, Some(9.0)).await, 9.0);
        // No provider, and no price anywhere.
        assert_eq!(price(&[], &custom, Some(9.0)).await, 9.0);
        assert_eq!(
            price(&[(GEN_AI_SYSTEM, "aws.bedrock")], &[], None).await,
            0.0
        );
    }

    fn bytes_to_json(bytes: &[u8]) -> Value {
        convert_any_value_to_json_value(Some(AnyValue {
            value: Some(any_value::Value::BytesValue(bytes.to_vec())),
        }))
    }

    #[test]
    fn bytes_value_utf8_is_decoded_and_binary_is_base64() {
        assert_eq!(bytes_to_json(br#"{"a":1}"#), json!({"a": 1}));
        assert_eq!(bytes_to_json(b"plain"), json!("plain"));
        assert_eq!(bytes_to_json(&[0xff, 0x00, 0xfe]), json!("/wD+"));
    }

    #[test]
    fn prompt_hash_stable_across_cc_versions() {
        let input_v1 = json!([
            {
                "role": "system",
                "content": [
                    {"text": "x-anthropic-billing-header: cc_version=2.1.112.186; cc_entrypoint=sdk-ts;", "type": "text"},
                    {"text": "You are Claude Code.", "type": "text"}
                ]
            }
        ]);
        let input_v2 = json!([
            {
                "role": "system",
                "content": [
                    {"text": "x-anthropic-billing-header: cc_version=2.2.0.1; cc_entrypoint=cli;", "type": "text"},
                    {"text": "You are Claude Code.", "type": "text"}
                ]
            }
        ]);
        let h1 = compute_prompt_hash(&Some(input_v1)).unwrap();
        let h2 = compute_prompt_hash(&Some(input_v2)).unwrap();
        assert_eq!(h1, h2);
    }

    #[test]
    fn prompt_hash_differs_when_body_differs() {
        let a = json!([{"role": "system", "content": "You are assistant A."}]);
        let b = json!([{"role": "system", "content": "You are assistant B completely different."}]);
        let ha = compute_prompt_hash(&Some(a)).unwrap();
        let hb = compute_prompt_hash(&Some(b)).unwrap();
        assert_ne!(ha, hb);
    }

    #[test]
    fn prompt_hash_stable_for_real_claude_agent_payload() {
        let make_input = |version: &str, cch: &str| {
            json!([
                {
                    "role": "system",
                    "content": [
                        {"text": format!("x-anthropic-billing-header: cc_version={version}; cc_entrypoint=sdk-ts; cch={cch};"), "type": "text"},
                        {"cache_control": {"type": "ephemeral"}, "text": "You are a Claude agent, built on Anthropic's Claude Agent SDK.", "type": "text"},
                        {"cache_control": {"type": "ephemeral"}, "text": "<role>\nYou are a senior portfolio manager orchestrating a research workflow.\n</role>", "type": "text"}
                    ]
                }
            ])
        };
        let h1 = compute_prompt_hash(&Some(make_input("2.1.104.8ec", "00000"))).unwrap();
        let h2 = compute_prompt_hash(&Some(make_input("2.2.0.abc", "ffffff"))).unwrap();
        assert_eq!(h1, h2);
    }
}

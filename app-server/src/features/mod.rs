/// This module contains feature flags that can be used to enable or disable certain features in the application.
// TODO: consider https://doc.rust-lang.org/reference/conditional-compilation.html instead
use crate::{env, llm};

const PRODUCER: &str = "producer";
const CONSUMER: &str = "consumer";

#[derive(Clone, Copy)]
pub enum Feature {
    UsageLimit,
    /// Remote storage, such as S3. On with the AWS key variables, or with any S3
    /// bucket configured (credentials then come from the SDK's default chain).
    Storage,
    /// Build all containers. If false, only lite part is used: app-server, postgres, frontend
    FullBuild,
    RabbitMQ,
    ClickhouseReadOnly,
    /// Sentry self-tracing tree. Requires a Sentry DSN.
    Tracing,
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    Clustering,
    /// Laminar internal self-tracing tree. Independent of Sentry — gated only
    /// on `ENABLE_TRACING` so it works without a Sentry DSN.
    InternalTracing,
    Signals,
    /// Signals route their LLM calls through a profile. Self-hosted only: cloud
    /// signals keep running on Laminar's internal keys.
    SignalLlmProfiles,
    /// Hosted signals gateway (`/v1/chat/completions`) that self-hosted
    /// deployments can point a signals LLM profile at. Cloud only.
    SignalsGateway,
    /// Ingestion-time user-task extraction (LAM-1880). Shares the
    /// LLM-provider condition with `Signals` but stays a separate flag —
    /// features are fine-grained so gating can diverge later.
    InputExtraction,
    Reports,
    /// Agent versioning (`src/agent_versioning`), with agents identified by
    /// their detected definitions instead of the system prompt's first
    /// sentence. Gated behind `AGENT_VERSIONING_ENABLED` (default off) and an
    /// LLM backend: without one, ingest would wait for definitions nothing can
    /// write and label no span.
    AgentVersioning,
    RateLimiter,
    /// Per-project data-ingestion rate limit (gRPC + HTTP OTLP traces).
    IngestionRateLimiter,
    /// Strip PII from span input/output via the pii-redactor gRPC service,
    /// gated per project by `projects.settings.piiMode`.
    PiiRedaction,
    /// Quickwit full-text search/indexing. Gated on `QUICKWIT_ENABLED`
    /// (default true).
    Quickwit,
    /// Hosted Harbor evals (`src/hosted_evals/`): trial sandboxes proxied to the
    /// sandbox provider (Daytona). Detached runs additionally need S3 storage.
    HostedEvals,
    /// Workspace audit log events (`src/audit/`). Gated on `AUDIT_LOG_ENABLED`
    /// (default true).
    AuditLog,
    /// API, CLI and MCP usage events to PostHog (`src/posthog/`). Gated on
    /// `POSTHOG_TELEMETRY` (default false; Laminar Cloud only).
    PostHog,
    /// `signal()` in SQL and the analyses that answer it. Laminar Cloud only,
    /// behind `SQL_SIGNAL_ENABLED` (default false), in builds with Signals.
    SqlSignal,
}

pub fn is_feature_enabled(feature: Feature) -> bool {
    match feature {
        Feature::UsageLimit => {
            std::env::var(env::connections::ENVIRONMENT) == Ok("PRODUCTION".to_string())
        }
        Feature::Storage => has_storage(|name| std::env::var(name).ok()),
        Feature::FullBuild => ["FULL", "PRODUCTION"].contains(
            &std::env::var(env::connections::ENVIRONMENT)
                .expect("ENVIRONMENT must be set")
                .as_str(),
        ),
        Feature::RabbitMQ => std::env::var(env::mq::URL).is_ok(),
        Feature::ClickhouseReadOnly => {
            std::env::var(env::clickhouse::RO_USER).is_ok()
                && std::env::var(env::clickhouse::RO_PASSWORD).is_ok()
        }
        Feature::Tracing => {
            std::env::var(env::observability::SENTRY_DSN).is_ok()
                && std::env::var(env::observability::ENABLE_TRACING).is_ok_and(|s| s == "true")
        }
        Feature::InternalTracing => {
            std::env::var(env::observability::ENABLE_TRACING).is_ok_and(|s| s == "true")
        }
        Feature::Clustering => has_llm_backend(),
        // Self-hosted signals can additionally pin a workspace LLM profile per
        // signal, so they boot even with neither env provider nor system workspace.
        Feature::Signals => has_llm_backend() || is_feature_enabled(Feature::SignalLlmProfiles),
        Feature::SignalLlmProfiles => !env::connections::LAMINAR_CLOUD.get(),
        Feature::SignalsGateway => env::connections::LAMINAR_CLOUD.get(),
        Feature::InputExtraction => has_llm_backend(),
        Feature::Reports => {
            std::env::var(env::observability::ENABLE_REPORTS).is_ok_and(|s| s == "true")
                && std::env::var(env::secrets::RESEND_API_KEY).is_ok_and(|s| !s.is_empty())
        }
        Feature::AgentVersioning => env::agent_versioning::ENABLED.get() && has_llm_backend(),
        Feature::RateLimiter => {
            std::env::var(env::connections::REDIS_URL).is_ok_and(|s| !s.is_empty())
                && std::env::var(env::rate_limit::HTTP_LIMIT).is_ok()
                && std::env::var(env::rate_limit::HTTP_PERIOD_SECS).is_ok()
        }
        Feature::IngestionRateLimiter => {
            std::env::var(env::connections::REDIS_URL).is_ok_and(|s| !s.is_empty())
                && std::env::var(env::rate_limit::INGESTION_LIMIT).is_ok()
                && std::env::var(env::rate_limit::INGESTION_PERIOD_SECS).is_ok()
        }
        Feature::PiiRedaction => {
            std::env::var(env::connections::PII_REDACTOR_URL).is_ok_and(|s| !s.is_empty())
        }
        Feature::Quickwit => env::quickwit::ENABLED.get(),
        Feature::AuditLog => env::audit::ENABLED.get(),
        Feature::HostedEvals => {
            std::env::var(env::hosted_evals::DAYTONA_API_KEY).is_ok_and(|s| !s.is_empty())
        }
        Feature::PostHog => env::posthog::ENABLED.get(),
        Feature::SqlSignal => {
            cfg!(feature = "signals")
                && env::connections::LAMINAR_CLOUD.get()
                && env::sql::SIGNAL_ENABLED.get()
        }
    }
}

/// The key variables count even when blank: Helm and compose pass unset ones as
/// "", and such a deployment may already reach S3 through an attached role.
fn has_storage(var: impl Fn(&str) -> Option<String>) -> bool {
    let has_bucket = |name| var(name).is_some_and(|v| !v.trim().is_empty());
    let has_keys = var(env::secrets::AWS_ACCESS_KEY_ID).is_some()
        && var(env::secrets::AWS_SECRET_ACCESS_KEY).is_some();
    has_keys
        || has_bucket(env::storage::S3_EXPORTS_BUCKET)
        || has_bucket(env::storage::DATASETS_BUCKET)
        || has_bucket(env::storage::HOSTED_EVALS_BUCKET)
}

/// An LLM-backed feature can run when calls have somewhere to go: the
/// `LLM_PROVIDER` env client, or global `llm_feature_routes` rows backed by the
/// system workspace's profiles (`LLM_SYSTEM_WORKSPACE_ID`).
fn has_llm_backend() -> bool {
    has_llm_provider() || has_system_workspace()
}

fn has_system_workspace() -> bool {
    std::env::var(env::llm::SYSTEM_WORKSPACE_ID)
        .is_ok_and(|s| s.trim().parse::<uuid::Uuid>().is_ok())
}

/// Mirrors the credential checks in `LlmClient::new` so LLM-backed
/// feature flags are true exactly when the env client would construct.
fn has_llm_provider() -> bool {
    let provider = std::env::var(env::llm::PROVIDER)
        .ok()
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    let has_llm_api_key = std::env::var(env::llm::API_KEY).is_ok_and(|s| !s.is_empty());
    match provider.as_str() {
        "gemini" | "openai" | "openai_responses" => has_llm_api_key,
        "azure_chat_completions" | "azure_responses" | "azure_anthropic" => {
            has_llm_api_key && llm::azure::has_endpoint()
        }
        "bedrock" => llm::has_bedrock_credentials(),
        "mock" => true,
        _ => false,
    }
}

pub fn enable_consumer() -> bool {
    match std::env::var(env::connections::OPERATION_MODE) {
        Ok(v) => v.trim().to_lowercase() == CONSUMER,
        Err(_) => true,
    }
}

pub fn enable_producer() -> bool {
    match std::env::var(env::connections::OPERATION_MODE) {
        Ok(v) => v.trim().to_lowercase() == PRODUCER,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage_with(vars: &[(&str, &str)]) -> bool {
        has_storage(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn storage_stays_on_with_key_variables_alone() {
        for value in ["key", ""] {
            assert!(storage_with(&[
                (env::secrets::AWS_ACCESS_KEY_ID, value),
                (env::secrets::AWS_SECRET_ACCESS_KEY, value),
            ]));
        }
    }

    #[test]
    fn storage_is_on_with_any_bucket_and_no_keys() {
        for bucket in [
            env::storage::S3_EXPORTS_BUCKET,
            env::storage::DATASETS_BUCKET,
            env::storage::HOSTED_EVALS_BUCKET,
        ] {
            assert!(storage_with(&[(bucket, "bucket")]));
            assert!(!storage_with(&[(bucket, " ")]));
        }
    }

    #[test]
    fn storage_is_off_without_keys_or_bucket() {
        assert!(!storage_with(&[]));
        assert!(!storage_with(&[(env::secrets::AWS_ACCESS_KEY_ID, "key")]));
        assert!(!storage_with(&[(env::secrets::AWS_REGION, "us-east-1")]));
    }

    #[test]
    fn bedrock_provider_accepts_keys_or_api_key() {
        for (key, secret, token, region, expected) in [
            ("key", "secret", "", "us-east-1", true),
            ("", "", "token", "us-east-1", true),
            ("key", "secret", "token", "us-east-1", true),
            ("key", "secret", "token", "", false),
            ("key", "", "", "us-east-1", false),
            ("", "", "", "us-east-1", false),
        ] {
            let vars = [
                (env::llm::PROVIDER, "bedrock"),
                (env::secrets::AWS_ACCESS_KEY_ID, key),
                (env::secrets::AWS_SECRET_ACCESS_KEY, secret),
                (env::secrets::AWS_BEARER_TOKEN_BEDROCK, token),
                (env::secrets::AWS_REGION, region),
            ];
            assert_eq!(
                llm::with_env_vars(&vars, has_llm_provider),
                expected,
                "{vars:?}"
            );
        }
    }
}

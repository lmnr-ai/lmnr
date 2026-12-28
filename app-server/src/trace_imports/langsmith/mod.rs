//! Imports traces from a LangSmith tracing project.
//!
//! `credentials`: `{apiKey, workspaceId?}` (`workspaceId` for an
//! organization-scoped key). `config`: `{projectName | projectId, baseUrl?}`,
//! `baseUrl` defaulting to LangSmith's US cloud
//! (`https://eu.api.smith.langchain.com` for EU, a self-hosted deployment's
//! API URL otherwise).

mod client;
mod runs;
mod translate;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use uuid::Uuid;

use self::{
    client::LangSmithClient,
    runs::{build_trace, trace_id_for},
};
use super::{
    source::{SourceError, TracePage, TraceSource},
    trace::ImportedTrace,
};
use crate::{
    data_plane::egress::{NO_REDIRECT_HTTP_CLIENT, check_url},
    env::trace_imports::MAX_SPANS_PER_TRACE,
};

pub const SOURCE_KIND: &str = "langsmith";
const DEFAULT_BASE_URL: &str = "https://api.smith.langchain.com";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credentials {
    api_key: String,
    #[serde(default)]
    workspace_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default)]
    project_name: Option<String>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    base_url: Option<String>,
}

pub struct LangSmithSource {
    client: LangSmithClient,
    project_name: Option<String>,
    /// Resolved from `project_name` on first use.
    project_id: OnceCell<String>,
}

/// The source for an import request. A user-supplied `baseUrl` goes through
/// the egress client, which only reaches public HTTPS addresses, and follows
/// no redirects: the API key travels in `x-api-key`, which reqwest would
/// forward to another host.
pub fn build(credentials: &Value, config: &Value) -> Result<LangSmithSource, SourceError> {
    let credentials: Credentials = serde_json::from_value(credentials.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid LangSmith credentials: {e}")))?;
    let config: Config = serde_json::from_value(config.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid LangSmith config: {e}")))?;
    let base_url = Url::parse(config.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL))
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid LangSmith baseUrl: {e}")))?;
    check_url(&base_url).map_err(|_| {
        SourceError::InvalidRequest("LangSmith baseUrl must be a public HTTPS URL".to_string())
    })?;
    LangSmithSource::new(
        NO_REDIRECT_HTTP_CLIENT.clone(),
        base_url,
        credentials,
        config,
    )
}

impl LangSmithSource {
    fn new(
        http: reqwest::Client,
        base_url: Url,
        credentials: Credentials,
        config: Config,
    ) -> Result<Self, SourceError> {
        if credentials.api_key.trim().is_empty() {
            return Err(SourceError::InvalidRequest(
                "LangSmith apiKey is required".to_string(),
            ));
        }
        let project_name = config.project_name.filter(|name| !name.is_empty());
        let project_id = match (config.project_id, &project_name) {
            (Some(id), _) => OnceCell::new_with(Some(id.to_string())),
            (None, Some(_)) => OnceCell::new(),
            (None, None) => {
                return Err(SourceError::InvalidRequest(
                    "LangSmith config needs projectName or projectId".to_string(),
                ));
            }
        };
        let workspace_id = credentials.workspace_id.filter(|id| !id.is_empty());
        Ok(Self {
            client: LangSmithClient::new(http, base_url, credentials.api_key, workspace_id),
            project_name,
            project_id,
        })
    }

    async fn project_id(&self) -> Result<&str, SourceError> {
        self.project_id
            .get_or_try_init(|| async {
                let name = self.project_name.as_deref().unwrap_or_default();
                self.client.find_project(name).await
            })
            .await
            .map(String::as_str)
    }
}

#[async_trait]
impl TraceSource for LangSmithSource {
    async fn count_traces(&self, since: DateTime<Utc>) -> Result<Option<u64>, SourceError> {
        let project_id = self.project_id().await?;
        self.client.count_traces(project_id, since).await
    }

    async fn list_traces(
        &self,
        since: DateTime<Utc>,
        cursor: Option<String>,
    ) -> Result<TracePage, SourceError> {
        let project_id = self.project_id().await?;
        let (trace_ids, next_cursor) = self
            .client
            .list_traces(project_id, since, cursor.as_deref())
            .await?;
        Ok(TracePage {
            trace_ids,
            next_cursor,
        })
    }

    async fn fetch_trace(
        &self,
        source_trace_id: &str,
        since: DateTime<Utc>,
    ) -> Result<ImportedTrace, SourceError> {
        let trace_id = self.trace_id(source_trace_id)?;
        let project_id = self.project_id().await?;
        let runs = self
            .client
            .trace_runs(
                project_id,
                &trace_id.to_string(),
                since,
                MAX_SPANS_PER_TRACE.get(),
            )
            .await?;
        if runs.is_empty() {
            return Err(SourceError::NotFound(format!(
                "LangSmith returned no runs for trace {source_trace_id}"
            )));
        }
        Ok(build_trace(trace_id, runs))
    }

    fn trace_id(&self, source_trace_id: &str) -> Result<Uuid, SourceError> {
        Uuid::parse_str(source_trace_id)
            .map(|_| trace_id_for(source_trace_id))
            .map_err(|e| SourceError::InvalidRequest(format!("Not a LangSmith trace id: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_partial_json, header, method, path, query_param, query_param_contains},
    };

    use super::*;

    const TRACE_ID: &str = "019b0c8e-0000-7000-8000-000000000001";
    const PROJECT_ID: &str = "11111111-2222-3333-4444-555555555555";

    fn source(server: &MockServer, config: Value) -> LangSmithSource {
        let credentials =
            serde_json::from_value(json!({"apiKey": "ls-key", "workspaceId": "ws-1"})).unwrap();
        // Plain HTTP to the mock, but redirects off as in `NO_REDIRECT_HTTP_CLIENT`.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        LangSmithSource::new(
            http,
            Url::parse(&server.uri()).unwrap(),
            credentials,
            serde_json::from_value(config).unwrap(),
        )
        .unwrap()
    }

    fn since() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    #[tokio::test]
    async fn resolves_the_project_by_name_and_lists_root_runs() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/v2/sessions"))
            .and(query_param("name", "prod"))
            .and(header("x-api-key", "ls-key"))
            .and(header("x-tenant-id", "ws-1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [
                    {"id": "00000000-0000-0000-0000-000000000000", "name": "prod-old"},
                    {"id": PROJECT_ID, "name": "prod"}
                ],
                "next_cursor": null
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/runs/query"))
            .and(body_partial_json(json!({
                "project_ids": [PROJECT_ID],
                "is_root": true,
                "min_start_time": "2026-12-01T00:00:00.000000Z",
                "cursor": "c1"
            })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [{"id": TRACE_ID}],
                "next_cursor": null
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/runs/stats"))
            .and(body_partial_json(
                json!({"session": [PROJECT_ID], "is_root": true}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"run_count": 42})))
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectName": "prod"}));
        let page = source
            .list_traces(since(), Some("c1".to_string()))
            .await
            .unwrap();
        assert_eq!(page.trace_ids, vec![TRACE_ID.to_string()]);
        assert_eq!(page.next_cursor, None);
        assert_eq!(source.count_traces(since()).await.unwrap(), Some(42));
    }

    #[tokio::test]
    async fn fetches_every_page_of_a_trace() {
        let server = MockServer::start().await;
        let run = |id: &str, parent: Option<&str>, order: &str| {
            json!({
                "id": id,
                "parent_run_ids": parent.map(|p| vec![p]).unwrap_or_default(),
                "dotted_order": order,
                "name": format!("run-{order}"),
                "run_type": "CHAIN",
                "start_time": "2026-12-02T10:00:00.000000Z",
                "end_time": "2026-12-02T10:00:01.000000Z",
                "inputs": {"q": order},
                "outputs": {"a": order}
            })
        };
        let child = "019b0c8e-0000-7000-8000-000000000002";
        Mock::given(method("GET"))
            .and(path(format!("/api/v2/traces/{TRACE_ID}/runs")))
            .and(query_param("project_id", PROJECT_ID))
            .and(query_param("min_start_time", "2026-12-01T00:00:00.000000Z"))
            .and(query_param_contains("max_start_time", "Z"))
            .and(query_param("cursor", "next"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [run(TRACE_ID, None, "a")],
                "next_cursor": null
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/api/v2/traces/{TRACE_ID}/runs")))
            .and(query_param("selects", "INPUTS"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "items": [run(child, Some(TRACE_ID), "a.b")],
                "next_cursor": "next"
            })))
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectId": PROJECT_ID}));
        let trace = source.fetch_trace(TRACE_ID, since()).await.unwrap();
        assert_eq!(trace.trace_id, Uuid::parse_str(TRACE_ID).unwrap());
        assert_eq!(trace.spans.len(), 2);
        let root = &trace.spans[0];
        assert_eq!(root.name, "run-a");
        assert_eq!(trace.spans[1].parent_span_id, Some(root.span_id));
        assert_eq!(root.attributes["lmnr.span.input"], json!(r#"{"q":"a"}"#));
    }

    #[tokio::test]
    async fn retries_rate_limits_and_reports_rejected_keys() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/runs/stats"))
            .respond_with(ResponseTemplate::new(429))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v1/runs/stats"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"run_count": 3})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/v2/runs/query"))
            .respond_with(ResponseTemplate::new(401).set_body_string("bad key"))
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectId": PROJECT_ID}));
        assert_eq!(source.count_traces(since()).await.unwrap(), Some(3));
        let error = source.list_traces(since(), None).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::Unauthorized(message) if message.contains("401")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn redirects_are_not_followed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/v1/runs/stats"))
            .respond_with(
                ResponseTemplate::new(307).insert_header("location", "https://elsewhere.example/"),
            )
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectId": PROJECT_ID}));
        let error = source.count_traces(since()).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::InvalidRequest(message) if message.contains("307")),
            "{error:?}"
        );
    }

    #[test]
    fn config_is_validated() {
        let build = |credentials: Value, config: Value| build(&credentials, &config).err();
        let key = json!({"apiKey": "k"});
        assert!(build(key.clone(), json!({})).is_some());
        assert!(build(json!({}), json!({"projectName": "p"})).is_some());
        assert!(
            build(
                key.clone(),
                json!({"projectName": "p", "baseUrl": "http://api.smith.langchain.com"})
            )
            .is_some()
        );
        assert!(
            build(
                key.clone(),
                json!({"projectName": "p", "baseUrl": "https://127.0.0.1"})
            )
            .is_some()
        );
        assert!(build(key.clone(), json!({"projectName": "p"})).is_none());
        assert!(
            build(
                key,
                json!({"projectId": PROJECT_ID, "baseUrl": "https://eu.api.smith.langchain.com"})
            )
            .is_none()
        );
    }
}

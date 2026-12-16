//! Imports traces from a Braintrust project's logs.
//!
//! `credentials`: `{apiKey}`. `config`: `{projectName | projectId, orgName?,
//! baseUrl?}`, `orgName` for a key whose user belongs to several
//! organizations, `baseUrl` defaulting to Braintrust's US API
//! (`https://api-eu.braintrust.dev` for EU, a self-hosted data plane's URL
//! otherwise).

mod client;
mod rows;
mod translate;

use std::collections::HashMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use uuid::Uuid;

use self::{
    client::{BraintrustClient, is_plain_id},
    rows::{Row, build_trace, root_span_id, trace_id_of},
};
use super::{
    source::{SourceError, TracePage, TraceSource},
    trace::ImportedTrace,
};
use crate::{
    data_plane::egress::{NO_REDIRECT_HTTP_CLIENT, check_url},
    env::trace_imports::MAX_SPANS_PER_TRACE,
};

pub const SOURCE_KIND: &str = "braintrust";
const DEFAULT_BASE_URL: &str = "https://api.braintrust.dev";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credentials {
    api_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default)]
    project_name: Option<String>,
    #[serde(default)]
    project_id: Option<Uuid>,
    #[serde(default)]
    org_name: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
}

pub struct BraintrustSource {
    client: BraintrustClient,
    project_name: Option<String>,
    org_name: Option<String>,
    /// Resolved from `project_name` on first use.
    project_id: OnceCell<Uuid>,
}

/// The source for an import request. A user-supplied `baseUrl` goes through
/// the egress client, which only reaches public HTTPS addresses and follows
/// no redirects, so the key goes nowhere but the base URL's host.
pub fn build(credentials: &Value, config: &Value) -> Result<BraintrustSource, SourceError> {
    let credentials: Credentials = serde_json::from_value(credentials.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid Braintrust credentials: {e}")))?;
    let config: Config = serde_json::from_value(config.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid Braintrust config: {e}")))?;
    let base_url = Url::parse(config.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL))
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid Braintrust baseUrl: {e}")))?;
    check_url(&base_url).map_err(|_| {
        SourceError::InvalidRequest("Braintrust baseUrl must be a public HTTPS URL".to_string())
    })?;
    BraintrustSource::new(
        NO_REDIRECT_HTTP_CLIENT.clone(),
        base_url,
        credentials,
        config,
    )
}

impl BraintrustSource {
    fn new(
        http: reqwest::Client,
        base_url: Url,
        credentials: Credentials,
        config: Config,
    ) -> Result<Self, SourceError> {
        if credentials.api_key.trim().is_empty() {
            return Err(SourceError::InvalidRequest(
                "Braintrust apiKey is required".to_string(),
            ));
        }
        let project_name = config.project_name.filter(|name| !name.is_empty());
        let project_id = match (config.project_id, &project_name) {
            (Some(id), _) => OnceCell::new_with(Some(id)),
            (None, Some(_)) => OnceCell::new(),
            (None, None) => {
                return Err(SourceError::InvalidRequest(
                    "Braintrust config needs projectName or projectId".to_string(),
                ));
            }
        };
        Ok(Self {
            client: BraintrustClient::new(http, base_url, credentials.api_key),
            project_name,
            org_name: config.org_name.filter(|name| !name.is_empty()),
            project_id,
        })
    }

    async fn project_id(&self) -> Result<Uuid, SourceError> {
        self.project_id
            .get_or_try_init(|| async {
                let name = self.project_name.as_deref().unwrap_or_default();
                self.client
                    .find_project(name, self.org_name.as_deref())
                    .await
            })
            .await
            .copied()
    }

    /// The traces' rows in one query, grouped by trace.
    async fn rows_by_trace(
        &self,
        source_trace_ids: &[String],
        max_rows: usize,
    ) -> Result<HashMap<String, Vec<Row>>, SourceError> {
        let project_id = self.project_id().await?;
        let rows = self
            .client
            .trace_rows(project_id, source_trace_ids, max_rows)
            .await?;
        let mut by_trace: HashMap<String, Vec<Row>> = HashMap::new();
        for row in rows {
            if let Some(root) = root_span_id(&row) {
                by_trace.entry(root.to_string()).or_default().push(row);
            }
        }
        Ok(by_trace)
    }
}

fn converted(source_trace_id: &str, rows: Option<Vec<Row>>) -> Result<ImportedTrace, SourceError> {
    let trace = build_trace(trace_id_of(source_trace_id), rows.unwrap_or_default());
    if trace.spans.is_empty() {
        return Err(SourceError::NotFound(format!(
            "Braintrust returned no spans for trace {source_trace_id}"
        )));
    }
    Ok(trace)
}

/// A batch's failure, once per trace (`SourceError` holds an
/// `anyhow::Error`, so it isn't `Clone`).
fn copy_error(error: &SourceError) -> SourceError {
    let message = error.to_string();
    match error {
        SourceError::InvalidRequest(_) => SourceError::InvalidRequest(message),
        SourceError::Unauthorized(_) => SourceError::Unauthorized(message),
        SourceError::NotFound(_) => SourceError::NotFound(message),
        SourceError::Unavailable(_) => SourceError::Unavailable(anyhow::anyhow!(message)),
    }
}

#[async_trait]
impl TraceSource for BraintrustSource {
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
        _since: DateTime<Utc>,
    ) -> Result<ImportedTrace, SourceError> {
        let ids = [source_trace_id.to_string()];
        let mut by_trace = self.rows_by_trace(&ids, MAX_SPANS_PER_TRACE.get()).await?;
        converted(source_trace_id, by_trace.remove(source_trace_id))
    }

    /// One query for the whole batch while it holds at most one trace's span
    /// cap. A rejected batch (past the cap, or a query Braintrust refused) is
    /// fetched trace by trace, so the cap and the failure stay per trace; any
    /// other failure is the whole batch's, and retrying each trace would only
    /// spend more of the rate limit.
    async fn fetch_traces(
        &self,
        source_trace_ids: &[String],
        since: DateTime<Utc>,
    ) -> Vec<Result<ImportedTrace, SourceError>> {
        let fetch_each = || async {
            let mut traces = Vec::with_capacity(source_trace_ids.len());
            for source_trace_id in source_trace_ids {
                traces.push(self.fetch_trace(source_trace_id, since).await);
            }
            traces
        };
        if source_trace_ids.len() <= 1 {
            return fetch_each().await;
        }
        match self
            .rows_by_trace(source_trace_ids, MAX_SPANS_PER_TRACE.get())
            .await
        {
            Ok(mut by_trace) => source_trace_ids
                .iter()
                .map(|id| converted(id, by_trace.remove(id)))
                .collect(),
            Err(SourceError::InvalidRequest(_)) => fetch_each().await,
            Err(error) => source_trace_ids
                .iter()
                .map(|_| Err(copy_error(&error)))
                .collect(),
        }
    }

    fn trace_id(&self, source_trace_id: &str) -> Result<Uuid, SourceError> {
        if !is_plain_id(source_trace_id) {
            return Err(SourceError::InvalidRequest(format!(
                "Not a Braintrust trace id: {source_trace_id:?}"
            )));
        }
        Ok(trace_id_of(source_trace_id))
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, Request, ResponseTemplate,
        matchers::{header, method, path, query_param},
    };

    use super::*;

    const PROJECT_ID: &str = "11111111-2222-3333-4444-555555555555";
    const ROOT_A: &str = "40dc07b9914732c686b7e4ae694f324c";
    const ROOT_B: &str = "50dc07b9914732c686b7e4ae694f324c";

    fn source(server: &MockServer, config: Value) -> BraintrustSource {
        let credentials = serde_json::from_value(json!({"apiKey": "bt-key"})).unwrap();
        // Plain HTTP to the mock, but redirects off as in `NO_REDIRECT_HTTP_CLIENT`.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        BraintrustSource::new(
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

    /// Matches a `/btql` request whose SQL contains every fragment.
    fn sql_contains(fragments: &'static [&'static str]) -> impl Fn(&Request) -> bool {
        move |request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let sql = body["query"].as_str().unwrap_or_default();
            fragments.iter().all(|fragment| sql.contains(fragment))
        }
    }

    fn span(root: &str, id: &str, parent: Option<&str>, name: &str) -> Value {
        json!({
            "id": format!("row-{id}"),
            "span_id": id,
            "root_span_id": root,
            "span_parents": parent.map(|p| vec![p]),
            "is_root": parent.is_none(),
            "span_attributes": {"name": name, "type": "task"},
            "input": {"q": name},
            "metrics": {"start": 1796212793.5, "end": 1796212794.0},
            "created": "2026-12-02T10:00:00Z",
        })
    }

    #[tokio::test]
    async fn resolves_the_project_by_name_then_counts_and_lists_roots() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/project"))
            .and(query_param("project_name", "prod"))
            .and(query_param("org_name", "acme"))
            .and(header("authorization", "Bearer bt-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "objects": [{"id": PROJECT_ID, "name": "prod", "org_id": "o1"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&[
                "SELECT count(*) AS traces FROM project_logs('11111111-2222-3333-4444-555555555555')",
                "WHERE is_root AND created >= '2026-12-01 00:00:00'",
            ]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": [{"traces": 42}]})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&[
                "SELECT root_span_id FROM",
                "ORDER BY _pagination_key DESC LIMIT 1000 OFFSET 'c''1'",
            ]))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-bt-cursor", "c2")
                    .set_body_json(json!({"data": [
                        {"root_span_id": ROOT_A},
                        {"root_span_id": ROOT_A},
                        {"root_span_id": "x' OR 1=1"}
                    ]})),
            )
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectName": "prod", "orgName": "acme"}));
        assert_eq!(source.count_traces(since()).await.unwrap(), Some(42));
        let page = source
            .list_traces(since(), Some("c'1".to_string()))
            .await
            .unwrap();
        assert_eq!(page.trace_ids, vec![ROOT_A.to_string()]);
        assert_eq!(page.next_cursor.as_deref(), Some("c2"));
    }

    #[tokio::test]
    async fn fetches_a_batch_of_traces_in_one_query_across_pages() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&[
                "WHERE root_span_id IN ('40dc07b9914732c686b7e4ae694f324c', '50dc07b9914732c686b7e4ae694f324c', 'ffff')",
                "OFFSET 'next'",
            ]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [span(ROOT_B, "000000000000000c", None, "b")]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["WHERE root_span_id IN ("]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    span(ROOT_A, "000000000000000a", None, "a"),
                    span(ROOT_A, "000000000000000b", Some("000000000000000a"), "a-child"),
                ],
                "cursor": "next"
            })))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectId": PROJECT_ID}));
        let ids = [ROOT_A.to_string(), ROOT_B.to_string(), "ffff".to_string()];
        let traces = source.fetch_traces(&ids, since()).await;
        let a = traces[0].as_ref().unwrap();
        assert_eq!(a.trace_id, trace_id_of(ROOT_A));
        assert_eq!(a.spans.len(), 2);
        assert_eq!(a.spans[1].parent_span_id, Some(0xa));
        assert_eq!(
            a.spans[0].attributes["lmnr.span.input"],
            json!(r#"{"q":"a"}"#)
        );
        assert_eq!(traces[1].as_ref().unwrap().spans[0].name, "b");
        assert!(matches!(traces[2], Err(SourceError::NotFound(_))));
    }

    #[tokio::test]
    async fn a_rejected_batch_is_fetched_trace_by_trace() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&[
                "IN ('40dc07b9914732c686b7e4ae694f324c', '50dc07b9914732c686b7e4ae694f324c')",
            ]))
            .respond_with(ResponseTemplate::new(400).set_body_string("too large"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["IN ('40dc07b9914732c686b7e4ae694f324c')"]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [span(ROOT_A, "000000000000000a", None, "a")]
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["IN ('50dc07b9914732c686b7e4ae694f324c')"]))
            .respond_with(ResponseTemplate::new(400).set_body_string("too large"))
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectId": PROJECT_ID}));
        let ids = [ROOT_A.to_string(), ROOT_B.to_string()];
        let traces = source.fetch_traces(&ids, since()).await;
        assert_eq!(traces[0].as_ref().unwrap().spans[0].name, "a");
        assert!(matches!(traces[1], Err(SourceError::InvalidRequest(_))));
    }

    #[tokio::test]
    async fn a_redirected_page_is_asked_for_in_smaller_pages() {
        let server = MockServer::start().await;
        let redirect =
            ResponseTemplate::new(303).insert_header("location", "https://storage.example/result");
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["LIMIT 200"]))
            .respond_with(redirect.clone())
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["LIMIT 100"]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [span(ROOT_A, "000000000000000a", None, "a")]
            })))
            .expect(1)
            .mount(&server)
            .await;

        let shrinking = source(&server, json!({"projectId": PROJECT_ID}));
        let trace = shrinking.fetch_trace(ROOT_A, since()).await.unwrap();
        assert_eq!(trace.spans[0].name, "a");

        // A single span still too large fails its trace.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .respond_with(redirect)
            .expect(8)
            .mount(&server)
            .await;
        let too_large = source(&server, json!({"projectId": PROJECT_ID}));
        let error = too_large.fetch_trace(ROOT_A, since()).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::InvalidRequest(message) if message.contains("single span")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_redirecting_base_url_is_reported() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/project"))
            .respond_with(
                ResponseTemplate::new(301).insert_header("location", "https://elsewhere.example/"),
            )
            .expect(1)
            .mount(&server)
            .await;
        let source = source(&server, json!({"projectName": "prod"}));
        let error = source.count_traces(since()).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::InvalidRequest(message) if message.contains("baseUrl")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn waits_out_rate_limits_and_reports_rejected_keys() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["count(*)"]))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["count(*)"]))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": [{"traces": "3"}]})),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&["SELECT root_span_id"]))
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
    async fn project_lookup_reads_every_page() {
        let server = MockServer::start().await;
        let last_of_first_page = "00000000-0000-0000-0000-000000000063";
        let first_page: Vec<Value> = (0..100)
            .map(|i| json!({"id": format!("00000000-0000-0000-0000-{i:012x}"), "name": "prod-old"}))
            .collect();
        Mock::given(method("GET"))
            .and(path("/v1/project"))
            .and(query_param("starting_after", last_of_first_page))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "objects": [{"id": PROJECT_ID, "name": "prod"}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/project"))
            .and(query_param("project_name", "prod"))
            .and(query_param("limit", "100"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"objects": first_page})))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/btql"))
            .and(sql_contains(&[
                "project_logs('11111111-2222-3333-4444-555555555555')",
            ]))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": [{"traces": 1}]})),
            )
            .mount(&server)
            .await;

        let source = source(&server, json!({"projectName": "prod"}));
        assert_eq!(source.count_traces(since()).await.unwrap(), Some(1));
    }

    #[tokio::test]
    async fn an_ambiguous_project_name_asks_for_the_org() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/project"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "objects": [
                    {"id": PROJECT_ID, "name": "prod"},
                    {"id": "22222222-2222-3333-4444-555555555555", "name": "prod"}
                ]
            })))
            .mount(&server)
            .await;
        let source = source(&server, json!({"projectName": "prod"}));
        let error = source.count_traces(since()).await.unwrap_err();
        assert!(matches!(error, SourceError::InvalidRequest(_)), "{error:?}");
    }

    #[test]
    fn config_is_validated() {
        let build = |credentials: Value, config: Value| build(&credentials, &config).err();
        let key = json!({"apiKey": "k"});
        assert!(build(key.clone(), json!({})).is_some());
        assert!(build(json!({}), json!({"projectName": "p"})).is_some());
        assert!(build(key.clone(), json!({"projectId": "not-a-uuid"})).is_some());
        assert!(
            build(
                key.clone(),
                json!({"projectName": "p", "baseUrl": "http://api.braintrust.dev"})
            )
            .is_some()
        );
        assert!(
            build(
                key.clone(),
                json!({"projectName": "p", "baseUrl": "https://10.0.0.1"})
            )
            .is_some()
        );
        assert!(build(key.clone(), json!({"projectName": "p"})).is_none());
        assert!(
            build(
                key,
                json!({"projectId": PROJECT_ID, "baseUrl": "https://api-eu.braintrust.dev"})
            )
            .is_none()
        );
    }

    #[test]
    fn trace_ids_must_be_plain() {
        let source = build(&json!({"apiKey": "k"}), &json!({"projectId": PROJECT_ID})).unwrap();
        assert_eq!(source.trace_id(ROOT_A).unwrap(), trace_id_of(ROOT_A));
        assert!(source.trace_id("a' OR '1").is_err());
    }
}

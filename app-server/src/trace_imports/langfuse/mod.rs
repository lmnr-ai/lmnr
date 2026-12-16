//! Imports traces from a Langfuse project.
//!
//! `credentials`: `{publicKey, secretKey}`, a project's API key pair (which
//! also names the project). `config`: `{baseUrl?}`, a self-hosted v4
//! deployment's URL or a Langfuse Cloud region's. Without it, the Cloud
//! region is the one that accepts the key.

mod client;
mod observations;
mod translate;

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::OnceCell;
use uuid::Uuid;

use self::{
    client::LangfuseClient,
    observations::{Observation, build_trace, trace_id},
};
use super::{
    ids::trace_id_of,
    source::{SourceError, TracePage, TraceSource},
    trace::ImportedTrace,
};
use crate::{
    data_plane::egress::{NO_REDIRECT_HTTP_CLIENT, check_url},
    env::trace_imports::MAX_SPANS_PER_TRACE,
};

pub const SOURCE_KIND: &str = "langfuse";
/// Langfuse Cloud's regions, EU (the SDKs' default) first. A key pair is
/// valid in its own region only.
const CLOUD_REGIONS: [&str; 4] = [
    "https://cloud.langfuse.com",
    "https://us.cloud.langfuse.com",
    "https://jp.cloud.langfuse.com",
    "https://hipaa.cloud.langfuse.com",
];
/// Observations are filtered by their own start time, and the listing's
/// bound is the root's. A child that starts before its root (an explicit
/// timestamp, clock skew) is still found within this margin.
const FETCH_MARGIN: Duration = Duration::hours(1);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credentials {
    public_key: String,
    secret_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default)]
    base_url: Option<String>,
}

/// The Cloud region found for each public key, so every copy batch of an
/// import doesn't probe the regions again.
static CLOUD_REGION_BY_KEY: LazyLock<Mutex<HashMap<String, Url>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct LangfuseSource {
    /// The configured base URL's client, or one per Cloud region.
    candidates: Vec<LangfuseClient>,
    /// Index of the candidate that accepts the key, found on first use.
    chosen: OnceCell<usize>,
    public_key: String,
    /// The listing's upper bound, fixed on its first page so every page reads
    /// the same range.
    listed_until: OnceCell<DateTime<Utc>>,
}

/// The source for an import request. A user-supplied `baseUrl` goes through
/// the egress client, which only reaches public HTTPS addresses and follows
/// no redirects, so the key goes nowhere but the base URL's host.
pub fn build(credentials: &Value, config: &Value) -> Result<LangfuseSource, SourceError> {
    let credentials: Credentials = serde_json::from_value(credentials.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid Langfuse credentials: {e}")))?;
    let config: Config = serde_json::from_value(config.clone())
        .map_err(|e| SourceError::InvalidRequest(format!("Invalid Langfuse config: {e}")))?;
    let base_urls = match config.base_url.filter(|url| !url.trim().is_empty()) {
        Some(base_url) => {
            let base_url = Url::parse(&base_url).map_err(|e| {
                SourceError::InvalidRequest(format!("Invalid Langfuse baseUrl: {e}"))
            })?;
            check_url(&base_url).map_err(|_| {
                SourceError::InvalidRequest(
                    "Langfuse baseUrl must be a public HTTPS URL".to_string(),
                )
            })?;
            vec![base_url]
        }
        // Constants, so they always parse.
        None => CLOUD_REGIONS
            .iter()
            .filter_map(|url| Url::parse(url).ok())
            .collect(),
    };
    LangfuseSource::new(NO_REDIRECT_HTTP_CLIENT.clone(), base_urls, credentials)
}

impl LangfuseSource {
    fn new(
        http: reqwest::Client,
        base_urls: Vec<Url>,
        credentials: Credentials,
    ) -> Result<Self, SourceError> {
        if credentials.public_key.trim().is_empty() || credentials.secret_key.trim().is_empty() {
            return Err(SourceError::InvalidRequest(
                "Langfuse publicKey and secretKey are required".to_string(),
            ));
        }
        let candidates = base_urls
            .into_iter()
            .map(|base_url| {
                LangfuseClient::new(
                    http.clone(),
                    base_url,
                    credentials.public_key.clone(),
                    credentials.secret_key.clone(),
                )
            })
            .collect();
        Ok(Self {
            candidates,
            chosen: OnceCell::new(),
            public_key: credentials.public_key,
            listed_until: OnceCell::new(),
        })
    }

    async fn client(&self) -> Result<&LangfuseClient, SourceError> {
        let index = self.chosen.get_or_try_init(|| self.find_region()).await?;
        Ok(&self.candidates[*index])
    }

    /// The candidate that accepts the key: the only one, the region found
    /// earlier for this key, or the first region that doesn't reject it.
    async fn find_region(&self) -> Result<usize, SourceError> {
        if self.candidates.len() <= 1 {
            return Ok(0);
        }
        let known = CLOUD_REGION_BY_KEY
            .lock()
            .ok()
            .and_then(|regions| regions.get(&self.public_key).cloned());
        log::debug!(
            "Langfuse import [region]: no baseUrl; cached region for {}: {:?}",
            self.public_key,
            known.as_ref().map(Url::as_str)
        );
        if let Some(index) = known.and_then(|url| {
            self.candidates
                .iter()
                .position(|candidate| candidate.base_url() == &url)
        }) {
            return Ok(index);
        }
        // A region that fails otherwise (an outage) may be the key's, so its
        // error outranks "rejected everywhere".
        let mut failure: Option<SourceError> = None;
        for (index, candidate) in self.candidates.iter().enumerate() {
            match candidate.check_key().await {
                Ok(()) => {
                    log::debug!(
                        "Langfuse import: key {} belongs to {}",
                        self.public_key,
                        candidate.base_url()
                    );
                    if let Ok(mut regions) = CLOUD_REGION_BY_KEY.lock() {
                        regions.insert(self.public_key.clone(), candidate.base_url().clone());
                    }
                    return Ok(index);
                }
                Err(SourceError::Unauthorized(_)) => {}
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        Err(failure.unwrap_or(SourceError::Unauthorized(
            "Every Langfuse Cloud region (EU, US, JP, HIPAA) rejected the key pair; \
             check it, or set baseUrl to your self-hosted Langfuse"
                .to_string(),
        )))
    }

    async fn listed_until(&self) -> DateTime<Utc> {
        *self.listed_until.get_or_init(|| async { Utc::now() }).await
    }

    /// The traces' observations in one paged query, grouped by trace.
    async fn observations_by_trace(
        &self,
        source_trace_ids: &[String],
        since: DateTime<Utc>,
    ) -> Result<HashMap<String, Vec<Observation>>, SourceError> {
        let observations = self
            .client()
            .await?
            .trace_observations(
                source_trace_ids,
                since - FETCH_MARGIN,
                Utc::now(),
                MAX_SPANS_PER_TRACE.get(),
            )
            .await?;
        let mut by_trace: HashMap<String, Vec<Observation>> = HashMap::new();
        for observation in observations {
            if let Some(trace) = trace_id(&observation) {
                by_trace
                    .entry(trace.to_string())
                    .or_default()
                    .push(observation);
            }
        }
        for id in source_trace_ids {
            log::debug!(
                "Langfuse import [fetch]: trace {id}: {} observations",
                by_trace.get(id).map(Vec::len).unwrap_or_default()
            );
        }
        Ok(by_trace)
    }
}

fn converted(
    source_trace_id: &str,
    observations: Option<Vec<Observation>>,
) -> Result<ImportedTrace, SourceError> {
    let trace = build_trace(source_trace_id, observations.unwrap_or_default());
    if trace.spans.is_empty() {
        return Err(SourceError::NotFound(format!(
            "Langfuse returned no observations for trace {source_trace_id}"
        )));
    }
    Ok(trace)
}

#[async_trait]
impl TraceSource for LangfuseSource {
    async fn count_traces(&self, since: DateTime<Utc>) -> Result<Option<u64>, SourceError> {
        let until = self.listed_until().await;
        let count = self.client().await?.count_traces(since, until).await;
        log::debug!("Langfuse import [count]: root observations since {since}: {count:?}");
        count
    }

    async fn list_traces(
        &self,
        since: DateTime<Utc>,
        cursor: Option<String>,
    ) -> Result<TracePage, SourceError> {
        let until = self.listed_until().await;
        let (trace_ids, next_cursor) = self
            .client()
            .await?
            .list_traces(since, until, cursor)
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
        let ids = [source_trace_id.to_string()];
        let mut by_trace = self.observations_by_trace(&ids, since).await?;
        converted(source_trace_id, by_trace.remove(source_trace_id))
    }

    /// One query for the whole batch while it holds at most one trace's span
    /// cap: Langfuse rate-limits per minute (30 requests on Hobby). A rejected
    /// batch (past the cap, or a request Langfuse refused) is fetched trace
    /// by trace, so the cap and the failure stay per trace; any other failure
    /// is the whole batch's.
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
        match self.observations_by_trace(source_trace_ids, since).await {
            Ok(mut by_trace) => source_trace_ids
                .iter()
                .map(|id| converted(id, by_trace.remove(id)))
                .collect(),
            Err(SourceError::InvalidRequest(_)) => fetch_each().await,
            Err(error) => source_trace_ids
                .iter()
                .map(|_| Err(error.duplicate()))
                .collect(),
        }
    }

    fn trace_id(&self, source_trace_id: &str) -> Result<Uuid, SourceError> {
        if source_trace_id.is_empty() {
            return Err(SourceError::InvalidRequest(
                "Empty Langfuse trace id".to_string(),
            ));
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
        matchers::{header, method, path, query_param, query_param_is_missing},
    };

    use super::*;

    const TRACE_A: &str = "b969528402e702490b39b959a3686ae2";
    const TRACE_B: &str = "c969528402e702490b39b959a3686ae2";
    const OBSERVATIONS: &str = "/api/public/v2/observations";

    fn source(server: &MockServer) -> LangfuseSource {
        let credentials =
            serde_json::from_value(json!({"publicKey": "pk", "secretKey": "sk"})).unwrap();
        // Plain HTTP to the mock, but redirects off as in `NO_REDIRECT_HTTP_CLIENT`.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        LangfuseSource::new(http, vec![Url::parse(&server.uri()).unwrap()], credentials).unwrap()
    }

    fn since() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    /// Matches a request whose `filter` names every trace id.
    fn filters_traces(ids: &'static [&'static str]) -> impl Fn(&Request) -> bool {
        move |request: &Request| {
            let filter = request
                .url
                .query_pairs()
                .find(|(key, _)| key == "filter")
                .map(|(_, value)| value.to_string())
                .unwrap_or_default();
            let filter: Value = serde_json::from_str(&filter).unwrap_or_default();
            filter[0]["column"] == "traceId"
                && filter[0]["operator"] == "any of"
                && filter[0]["value"] == json!(ids)
        }
    }

    fn observation(trace: &str, id: &str, parent: Option<&str>, name: &str) -> Value {
        json!({
            "id": id,
            "traceId": trace,
            "parentObservationId": parent,
            "isRootObservation": parent.is_none(),
            "type": "SPAN",
            "name": name,
            "level": "DEFAULT",
            "startTime": "2026-12-02T10:00:00.000Z",
            "endTime": "2026-12-02T10:00:01.500Z",
            "input": "{\"q\": 1}",
            "output": "done",
            "metadata": {},
        })
    }

    #[tokio::test]
    async fn counts_and_lists_root_traces() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/public/v2/metrics"))
            .and(header("authorization", "Basic cGs6c2s="))
            .and(|request: &Request| {
                let query = request
                    .url
                    .query_pairs()
                    .find(|(key, _)| key == "query")
                    .map(|(_, value)| value.to_string())
                    .unwrap_or_default();
                let query: Value = serde_json::from_str(&query).unwrap_or_default();
                query["view"] == "observations"
                    && query["filters"][0]["column"] == "isRootObservation"
                    && query["fromTimestamp"] == "2026-12-01T00:00:00.000Z"
            })
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": [{"count_count": "42"}]})),
            )
            .expect(1)
            .mount(&server)
            .await;
        // An empty page with a cursor isn't the end of the listing.
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("isRootObservation", "true"))
            .and(query_param("fields", "core"))
            .and(query_param("fromStartTime", "2026-12-01T00:00:00.000Z"))
            .and(query_param("limit", "1000"))
            .and(query_param("cursor", "c1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [], "meta": {"cursor": "c2"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("cursor", "c2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    observation(TRACE_A, "000000000000000a", None, "a"),
                    observation(TRACE_A, "000000000000000b", None, "a-app-root"),
                    observation(TRACE_B, "000000000000000c", None, "b"),
                ],
                "meta": {}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server);
        assert_eq!(source.count_traces(since()).await.unwrap(), Some(42));
        let page = source
            .list_traces(since(), Some("c1".to_string()))
            .await
            .unwrap();
        assert_eq!(
            page.trace_ids,
            vec![TRACE_A.to_string(), TRACE_B.to_string()]
        );
        assert_eq!(page.next_cursor, None);
    }

    #[tokio::test]
    async fn an_unavailable_count_is_unknown() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/public/v2/metrics"))
            .respond_with(ResponseTemplate::new(429).set_body_string("daily limit"))
            .expect(1)
            .mount(&server)
            .await;
        assert_eq!(source(&server).count_traces(since()).await.unwrap(), None);
    }

    #[tokio::test]
    async fn fetches_a_batch_of_traces_in_one_query_across_pages() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_A, TRACE_B, "ffff"]))
            .and(query_param("cursor", "next"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [observation(TRACE_B, "000000000000000c", None, "b")],
                "meta": {}
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_A, TRACE_B, "ffff"]))
            .and(query_param(
                "fields",
                "core,basic,time,io,metadata,model,usage,prompt,trace_context",
            ))
            // The listing's bound less the margin.
            .and(query_param("fromStartTime", "2026-11-30T23:00:00.000Z"))
            .and(query_param_is_missing("cursor"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [
                    observation(TRACE_A, "000000000000000b", Some("000000000000000a"), "a-child"),
                    observation(TRACE_A, "000000000000000a", None, "a"),
                ],
                "meta": {"cursor": "next"}
            })))
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server);
        let ids = [TRACE_A.to_string(), TRACE_B.to_string(), "ffff".to_string()];
        let traces = source.fetch_traces(&ids, since()).await;
        let a = traces[0].as_ref().unwrap();
        assert_eq!(a.trace_id, trace_id_of(TRACE_A));
        assert_eq!(a.spans.len(), 2);
        let span = |name: &str| a.spans.iter().find(|span| span.name == name).unwrap();
        assert_eq!(span("a-child").parent_span_id, Some(0xa));
        assert_eq!(span("a").attributes["lmnr.span.input"], json!("{\"q\": 1}"));
        assert_eq!(traces[1].as_ref().unwrap().spans[0].name, "b");
        assert!(matches!(traces[2], Err(SourceError::NotFound(_))));
    }

    #[tokio::test]
    async fn truncated_metadata_is_read_in_full() {
        let server = MockServer::start().await;
        let cut = "x".repeat(200);
        let full = "x".repeat(300);
        let mut root = observation(TRACE_A, "000000000000000a", None, "a");
        root["metadata"] = json!({"prompt": cut, "short": "s"});
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("expandMetadata", "prompt"))
            .and(query_param("fields", "core,metadata"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [{
                    "id": "000000000000000a",
                    "traceId": TRACE_A,
                    "metadata": {"prompt": full, "short": "s"},
                }],
                "meta": {}
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param_is_missing("expandMetadata"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"data": [root], "meta": {}})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let trace = source(&server).fetch_trace(TRACE_A, since()).await.unwrap();
        assert_eq!(
            trace.spans[0].attributes["lmnr.association.properties.metadata.prompt"],
            json!(full)
        );
    }

    #[tokio::test]
    async fn a_rejected_batch_is_fetched_trace_by_trace() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_A, TRACE_B]))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad filter"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_A]))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [observation(TRACE_A, "000000000000000a", None, "a")],
                "meta": {}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_B]))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad filter"))
            .mount(&server)
            .await;

        let source = source(&server);
        let traces = source
            .fetch_traces(&[TRACE_A.to_string(), TRACE_B.to_string()], since())
            .await;
        assert_eq!(traces[0].as_ref().unwrap().spans[0].name, "a");
        assert!(matches!(traces[1], Err(SourceError::InvalidRequest(_))));
    }

    #[tokio::test]
    async fn a_page_too_large_is_asked_for_in_smaller_pages() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("limit", "100"))
            .respond_with(ResponseTemplate::new(413).set_body_string("over 5 MB"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("limit", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [observation(TRACE_A, "000000000000000a", None, "a")],
                "meta": {}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let trace = source(&server).fetch_trace(TRACE_A, since()).await.unwrap();
        assert_eq!(trace.spans[0].name, "a");
    }

    #[tokio::test]
    async fn waits_out_rate_limits_and_reports_rejected_keys() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("isRootObservation", "true"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(query_param("isRootObservation", "true"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [observation(TRACE_A, "000000000000000a", None, "a")],
                "meta": {}
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .and(filters_traces(&[TRACE_A]))
            .respond_with(ResponseTemplate::new(401).set_body_string("Invalid credentials"))
            .expect(1)
            .mount(&server)
            .await;

        let source = source(&server);
        let page = source.list_traces(since(), None).await.unwrap();
        assert_eq!(page.trace_ids, vec![TRACE_A.to_string()]);
        let error = source.fetch_trace(TRACE_A, since()).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::Unauthorized(message) if message.contains("401")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn an_old_self_hosted_langfuse_or_a_redirect_is_reported() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let error = source(&server)
            .list_traces(since(), None)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, SourceError::InvalidRequest(message) if message.contains("v4")),
            "{error:?}"
        );

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .respond_with(
                ResponseTemplate::new(301).insert_header("location", "https://elsewhere.example/"),
            )
            .expect(1)
            .mount(&server)
            .await;
        let error = source(&server)
            .list_traces(since(), None)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, SourceError::InvalidRequest(message) if message.contains("baseUrl")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn without_a_base_url_the_region_is_the_one_that_accepts_the_key() {
        let (eu, us) = (MockServer::start().await, MockServer::start().await);
        Mock::given(method("GET"))
            .and(path("/api/public/projects"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Invalid credentials"))
            .expect(1)
            .mount(&eu)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/public/projects"))
            .and(header("authorization", "Basic cGstcmVnaW9uOnNr"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
            .expect(1)
            .mount(&us)
            .await;
        Mock::given(method("GET"))
            .and(path(OBSERVATIONS))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": [observation(TRACE_A, "000000000000000a", None, "a")],
                "meta": {}
            })))
            .expect(2)
            .mount(&us)
            .await;

        let regions = || {
            let credentials =
                serde_json::from_value(json!({"publicKey": "pk-region", "secretKey": "sk"}))
                    .unwrap();
            let urls = vec![
                Url::parse(&eu.uri()).unwrap(),
                Url::parse(&us.uri()).unwrap(),
            ];
            LangfuseSource::new(reqwest::Client::new(), urls, credentials).unwrap()
        };
        let page = regions().list_traces(since(), None).await.unwrap();
        assert_eq!(page.trace_ids, vec![TRACE_A.to_string()]);
        // The next source for the key (the next copy batch) doesn't probe again.
        let page = regions().list_traces(since(), None).await.unwrap();
        assert_eq!(page.trace_ids, vec![TRACE_A.to_string()]);
    }

    #[tokio::test]
    async fn a_key_every_region_rejects_is_unauthorized() {
        let (eu, us) = (MockServer::start().await, MockServer::start().await);
        for server in [&eu, &us] {
            Mock::given(method("GET"))
                .and(path("/api/public/projects"))
                .respond_with(ResponseTemplate::new(401))
                .expect(1)
                .mount(server)
                .await;
        }
        let credentials =
            serde_json::from_value(json!({"publicKey": "pk-nowhere", "secretKey": "sk"})).unwrap();
        let urls = vec![
            Url::parse(&eu.uri()).unwrap(),
            Url::parse(&us.uri()).unwrap(),
        ];
        let source = LangfuseSource::new(reqwest::Client::new(), urls, credentials).unwrap();
        let error = source.list_traces(since(), None).await.unwrap_err();
        assert!(
            matches!(&error, SourceError::Unauthorized(message) if message.contains("baseUrl")),
            "{error:?}"
        );
    }

    #[test]
    fn config_is_validated() {
        let build = |credentials: Value, config: Value| build(&credentials, &config).err();
        let keys = json!({"publicKey": "pk", "secretKey": "sk"});
        assert!(build(json!({"publicKey": "pk"}), json!({})).is_some());
        assert!(build(json!({"publicKey": "pk", "secretKey": " "}), json!({})).is_some());
        assert!(
            build(
                keys.clone(),
                json!({"baseUrl": "http://cloud.langfuse.com"})
            )
            .is_some()
        );
        assert!(build(keys.clone(), json!({"baseUrl": "https://10.0.0.1"})).is_some());
        // No base URL (or an empty one): every Cloud region is a candidate.
        for config in [json!({}), json!({"baseUrl": ""})] {
            let source = super::build(&keys, &config).unwrap();
            assert_eq!(source.candidates.len(), CLOUD_REGIONS.len());
        }
        assert!(build(keys, json!({"baseUrl": "https://us.cloud.langfuse.com"})).is_none());
    }
}

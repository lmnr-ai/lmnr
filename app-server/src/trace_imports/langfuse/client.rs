//! Langfuse's public API, v2 read endpoints: `GET /api/public/v2/observations`
//! (the only row-level read Langfuse Cloud still serves) and
//! `GET /api/public/v2/metrics`. Auth is HTTP basic with the project's public
//! and secret key.

use std::{collections::HashMap, time::Duration};

use anyhow::anyhow;
use backon::Retryable;
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::{RequestBuilder, StatusCode, Url, header::HeaderMap};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use super::observations::{Observation, observation_id, trace_id};
use crate::{trace_imports::source::SourceError, utils::retry::bounded_attempts};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const OBSERVATIONS_PATH: &str = "api/public/v2/observations";
const METRICS_PATH: &str = "api/public/v2/metrics";
const PROJECTS_PATH: &str = "api/public/projects";
/// How much of each response body the debug log shows.
const DEBUG_BODY_CHARS: usize = 1500;
/// The largest page the observations endpoint serves.
const LIST_PAGE_SIZE: u32 = 1000;
/// Responses are capped at 5 MB, and a page with `io` holds whole LLM
/// payloads. A page Langfuse refuses as too large is asked for again at half
/// the size.
const ROWS_PAGE_SIZE: u32 = 100;
/// Field groups a trace is converted from.
const ROW_FIELDS: &str = "core,basic,time,io,metadata,model,usage,prompt,trace_context";
/// Metadata values are cut to this many characters unless their key is named
/// in `expandMetadata`.
const METADATA_TRUNCATION_CHARS: usize = 200;
/// Pages may be empty while a cursor is present; a listing reads this many in
/// a row before it returns an empty page.
const MAX_EMPTY_PAGES: usize = 20;
/// Langfuse rate-limits per organization per minute (30 on Hobby); a 429
/// says how long to wait.
const RETRIES: usize = 8;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

pub struct LangfuseClient {
    http: reqwest::Client,
    base_url: Url,
    public_key: String,
    secret_key: String,
}

#[derive(Deserialize)]
struct ObservationsPage {
    #[serde(default)]
    data: Vec<Observation>,
    #[serde(default)]
    meta: PageMeta,
}

#[derive(Deserialize, Default)]
struct PageMeta {
    #[serde(default)]
    cursor: Option<String>,
    /// Langfuse explains an empty page that still has a cursor here.
    #[serde(default)]
    comment: Option<String>,
}

#[derive(Deserialize)]
struct Metrics {
    #[serde(default)]
    data: Vec<Map<String, Value>>,
}

enum CallError {
    /// Worth another attempt: a 5xx, a network failure, or rate limiting
    /// (with the delay Langfuse asked for).
    Retry(SourceError, Option<Duration>),
    Fail(SourceError),
    /// 413: the page is over Langfuse's response size cap.
    TooLarge(SourceError),
}

impl From<CallError> for SourceError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Retry(e, _) | CallError::Fail(e) | CallError::TooLarge(e) => e,
        }
    }
}

fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let seconds: u64 = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// Metadata keys whose value may have been cut, to ask for in full. Keys
/// holding a comma can't be named in the comma-separated `expandMetadata`.
fn truncated_metadata_keys(observations: &[Observation]) -> Vec<String> {
    let mut keys: Vec<String> = observations
        .iter()
        .filter_map(|observation| observation.get("metadata")?.as_object())
        .flatten()
        .filter(|(key, value)| {
            !key.contains(',')
                && value
                    .as_str()
                    .is_some_and(|value| value.chars().count() >= METADATA_TRUNCATION_CHARS)
        })
        .map(|(key, _)| key.clone())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// One observation's identifying fields, for the debug log.
fn summary(observation: &Observation) -> String {
    let field = |key: &str| observation.get(key).cloned().unwrap_or(Value::Null);
    format!(
        "id={} traceId={} type={} name={} startTime={} parent={} isRoot={}",
        field("id"),
        field("traceId"),
        field("type"),
        field("name"),
        field("startTime"),
        field("parentObservationId"),
        field("isRootObservation"),
    )
}

impl LangfuseClient {
    pub fn new(
        http: reqwest::Client,
        mut base_url: Url,
        public_key: String,
        secret_key: String,
    ) -> Self {
        // `Url::join` replaces the last segment of a base without a trailing
        // slash, which would drop a self-hosted deployment's path prefix.
        if !base_url.path().ends_with('/') {
            base_url.set_path(&format!("{}/", base_url.path()));
        }
        Self {
            http,
            base_url,
            public_key,
            secret_key,
        }
    }

    pub fn base_url(&self) -> &Url {
        &self.base_url
    }

    /// Whether this deployment accepts the key pair: `GET /api/public/projects`
    /// returns the key's project. A key of another Cloud region gets a 401.
    pub async fn check_key(&self) -> Result<(), SourceError> {
        let result: Result<Value, _> = self.call(|| self.get(PROJECTS_PATH), 2).await;
        match result {
            Ok(projects) => {
                log::debug!(
                    "Langfuse import [region]: {} accepts the key; projects: {projects}",
                    self.base_url
                );
                Ok(())
            }
            Err(e) => {
                let e = SourceError::from(e);
                log::debug!(
                    "Langfuse import [region]: {} rejects the key: {e}",
                    self.base_url
                );
                Err(e)
            }
        }
    }

    /// Root observations (≈ traces) started in `[since, until)`, from the
    /// Metrics API. Hobby plans allow it 100 calls a day, so it gets one
    /// attempt, and any failure but a rejected key leaves the count unknown.
    pub async fn count_traces(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Option<u64>, SourceError> {
        let query = json!({
            "view": "observations",
            "metrics": [{"measure": "count", "aggregation": "count"}],
            "filters": [{
                "column": "isRootObservation",
                "operator": "=",
                "value": true,
                "type": "boolean",
            }],
            "fromTimestamp": rfc3339(since),
            "toTimestamp": rfc3339(until),
        })
        .to_string();
        let result: Result<Metrics, _> = self
            .call(|| self.get(METRICS_PATH).query(&[("query", &query)]), 0)
            .await;
        match result {
            // One row, keyed by the aggregation (`count_count`).
            Ok(metrics) => Ok(metrics.data.first().and_then(|row| {
                row.values().find_map(|value| match value {
                    Value::Number(n) => n.as_u64(),
                    Value::String(s) => s.parse().ok(),
                    _ => None,
                })
            })),
            Err(CallError::Fail(e @ SourceError::Unauthorized(_))) => Err(e),
            Err(e) => {
                log::warn!(
                    "Langfuse import: trace count unavailable: {}",
                    SourceError::from(e)
                );
                Ok(None)
            }
        }
    }

    /// One page of trace ids whose root observation started in
    /// `[since, until)`, newest first.
    pub async fn list_traces(
        &self,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
        mut cursor: Option<String>,
    ) -> Result<(Vec<String>, Option<String>), SourceError> {
        let limit = LIST_PAGE_SIZE.to_string();
        let (from, to) = (rfc3339(since), rfc3339(until));
        let first_page = cursor.is_none();
        log::debug!(
            "Langfuse import [list]: base {}, root observations started in [{from}, {to}), cursor {:?}",
            self.base_url,
            cursor
        );
        for attempt in 0..MAX_EMPTY_PAGES {
            let mut query = vec![
                ("fields", "core"),
                ("isRootObservation", "true"),
                ("fromStartTime", from.as_str()),
                ("toStartTime", to.as_str()),
                ("limit", limit.as_str()),
            ];
            query.extend(cursor.as_deref().map(|cursor| ("cursor", cursor)));
            let page: ObservationsPage = self
                .call(|| self.get(OBSERVATIONS_PATH).query(&query), RETRIES)
                .await?;
            let mut ids: Vec<String> = Vec::with_capacity(page.data.len());
            for id in page.data.iter().filter_map(trace_id) {
                if !ids.iter().any(|seen| seen == id) {
                    ids.push(id.to_string());
                }
            }
            log::debug!(
                "Langfuse import [list]: page {attempt}: {} root observations, {} distinct traces, \
                 next cursor: {}, comment: {:?}",
                page.data.len(),
                ids.len(),
                page.meta.cursor.is_some(),
                page.meta.comment
            );
            for observation in page.data.iter().take(5) {
                log::debug!("Langfuse import [list]:   e.g. {}", summary(observation));
            }
            cursor = page.meta.cursor.filter(|cursor| !cursor.is_empty());
            if first_page && attempt == 0 && ids.is_empty() && cursor.is_none() {
                self.diagnose_empty_listing(since, until).await;
            }
            // An empty page with a cursor isn't the end.
            if !ids.is_empty() || cursor.is_none() {
                return Ok((ids, cursor));
            }
        }
        log::debug!(
            "Langfuse import [list]: {MAX_EMPTY_PAGES} empty pages in a row; returning an empty page \
             with a cursor"
        );
        Ok((Vec::new(), cursor))
    }

    /// Every observation of the given traces started in `[since, until)`,
    /// failing once there are more than `max_rows`. Metadata values Langfuse
    /// cut are read again in full.
    pub async fn trace_observations(
        &self,
        trace_ids: &[String],
        since: DateTime<Utc>,
        until: DateTime<Utc>,
        max_rows: usize,
    ) -> Result<Vec<Observation>, SourceError> {
        let mut observations = self
            .observations(trace_ids, since, until, ROW_FIELDS, None, max_rows)
            .await?;
        let keys = truncated_metadata_keys(&observations);
        log::debug!(
            "Langfuse import [fetch]: {} observations for {} traces in [{}, {}); metadata keys to \
             read in full: {keys:?}",
            observations.len(),
            trace_ids.len(),
            rfc3339(since),
            rfc3339(until)
        );
        if keys.is_empty() {
            return Ok(observations);
        }
        let expanded = self
            .observations(
                trace_ids,
                since,
                until,
                "core,metadata",
                Some(&keys.join(",")),
                max_rows,
            )
            .await?;
        let mut full: HashMap<String, Value> = expanded
            .into_iter()
            .filter_map(|mut observation| {
                let metadata = observation.remove("metadata")?;
                Some((observation_id(&observation)?.to_string(), metadata))
            })
            .collect();
        for observation in &mut observations {
            if let Some(metadata) = observation_id(observation).and_then(|id| full.remove(id)) {
                observation.insert("metadata".to_string(), metadata);
            }
        }
        Ok(observations)
    }

    async fn observations(
        &self,
        trace_ids: &[String],
        since: DateTime<Utc>,
        until: DateTime<Utc>,
        fields: &str,
        expand_metadata: Option<&str>,
        max_rows: usize,
    ) -> Result<Vec<Observation>, SourceError> {
        let filter = json!([{
            "type": "stringOptions",
            "column": "traceId",
            "operator": "any of",
            "value": trace_ids,
        }])
        .to_string();
        let (from, to) = (rfc3339(since), rfc3339(until));
        let mut observations: Vec<Observation> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut page_size = ROWS_PAGE_SIZE;
        loop {
            let limit = page_size.to_string();
            let mut query = vec![
                ("fields", fields),
                ("filter", filter.as_str()),
                ("fromStartTime", from.as_str()),
                ("toStartTime", to.as_str()),
                ("limit", limit.as_str()),
            ];
            query.extend(expand_metadata.map(|keys| ("expandMetadata", keys)));
            query.extend(cursor.as_deref().map(|cursor| ("cursor", cursor)));
            let page: ObservationsPage = match self
                .call(|| self.get(OBSERVATIONS_PATH).query(&query), RETRIES)
                .await
            {
                Ok(page) => page,
                Err(CallError::TooLarge(_)) if page_size > 1 => {
                    log::debug!("Langfuse import [fetch]: page of {page_size} too large; halving");
                    page_size /= 2;
                    continue;
                }
                Err(CallError::TooLarge(e)) => {
                    return Err(SourceError::InvalidRequest(format!(
                        "A single Langfuse observation is too large to read: {e}"
                    )));
                }
                Err(e) => return Err(e.into()),
            };
            log::debug!(
                "Langfuse import [fetch]: {} traces, fields {fields}, page of {page_size}: {} \
                 observations, next cursor: {}, comment: {:?}",
                trace_ids.len(),
                page.data.len(),
                page.meta.cursor.is_some(),
                page.meta.comment
            );
            observations.extend(page.data);
            if observations.len() > max_rows {
                return Err(SourceError::InvalidRequest(format!(
                    "The trace has more than {max_rows} spans"
                )));
            }
            cursor = page.meta.cursor.filter(|cursor| !cursor.is_empty());
            if cursor.is_none() {
                return Ok(observations);
            }
        }
    }

    /// Debug only: when the listing finds no root observation, what the
    /// project holds, to tell a wrong window or filter from an empty project.
    async fn diagnose_empty_listing(&self, since: DateTime<Utc>, until: DateTime<Utc>) {
        log::debug!("Langfuse import [diagnose]: the listing found no root observations; probing");
        let (from, to) = (rfc3339(since), rfc3339(until));
        let probes: [(&str, Vec<(&str, &str)>); 3] = [
            (
                "any observation in the same window (no isRootObservation filter)",
                vec![
                    ("fields", "core,basic"),
                    ("fromStartTime", from.as_str()),
                    ("toStartTime", to.as_str()),
                    ("limit", "5"),
                ],
            ),
            (
                "the project's newest observations, any time (from 2020)",
                vec![
                    ("fields", "core,basic"),
                    ("fromStartTime", "2020-01-01T00:00:00.000Z"),
                    ("toStartTime", to.as_str()),
                    ("limit", "5"),
                ],
            ),
            (
                "the newest root observations, any time (from 2020)",
                vec![
                    ("fields", "core,basic"),
                    ("isRootObservation", "true"),
                    ("fromStartTime", "2020-01-01T00:00:00.000Z"),
                    ("toStartTime", to.as_str()),
                    ("limit", "5"),
                ],
            ),
        ];
        for (what, query) in probes {
            let result: Result<ObservationsPage, _> = self
                .call(|| self.get(OBSERVATIONS_PATH).query(&query), 0)
                .await;
            match result {
                Ok(page) => {
                    log::debug!(
                        "Langfuse import [diagnose]: {what}: {} rows, next cursor: {}, comment: {:?}",
                        page.data.len(),
                        page.meta.cursor.is_some(),
                        page.meta.comment
                    );
                    for observation in &page.data {
                        log::debug!("Langfuse import [diagnose]:   {}", summary(observation));
                    }
                }
                Err(e) => log::debug!(
                    "Langfuse import [diagnose]: {what}: failed: {}",
                    SourceError::from(e)
                ),
            }
        }
        for (what, root_only) in [("all observations", false), ("root observations", true)] {
            let filters = if root_only {
                json!([{"column": "isRootObservation", "operator": "=", "value": true, "type": "boolean"}])
            } else {
                json!([])
            };
            let query = json!({
                "view": "observations",
                "metrics": [{"measure": "count", "aggregation": "count"}],
                "filters": filters,
                "fromTimestamp": from,
                "toTimestamp": to,
            })
            .to_string();
            let result: Result<Value, _> = self
                .call(|| self.get(METRICS_PATH).query(&[("query", &query)]), 0)
                .await;
            match result {
                Ok(metrics) => log::debug!(
                    "Langfuse import [diagnose]: metrics count of {what} in the window: {metrics}"
                ),
                Err(e) => log::debug!(
                    "Langfuse import [diagnose]: metrics count of {what} failed: {}",
                    SourceError::from(e)
                ),
            }
        }
    }

    fn get(&self, path: &str) -> RequestBuilder {
        // `path` is a relative literal, so it always joins.
        let url = self
            .base_url
            .join(path)
            .unwrap_or_else(|_| self.base_url.clone());
        self.http
            .get(url)
            .timeout(REQUEST_TIMEOUT)
            .basic_auth(&self.public_key, Some(&self.secret_key))
            .header(reqwest::header::ACCEPT_ENCODING, "gzip")
    }

    /// Sends the request, retrying rate limits (after Langfuse's
    /// `Retry-After`), 5xx (including Cloudflare's 524 on a slow scan) and
    /// network failures with backoff.
    async fn call<T: DeserializeOwned>(
        &self,
        request: impl Fn() -> RequestBuilder,
        retries: usize,
    ) -> Result<T, CallError> {
        let attempt = || async {
            let request = request().build().map_err(|e| {
                CallError::Fail(SourceError::Unavailable(anyhow!("Invalid request: {e}")))
            })?;
            let url = request.url().clone();
            let started = std::time::Instant::now();
            log::debug!("Langfuse import [http]: GET {url}");
            let response = self.http.execute(request).await.map_err(|e| {
                log::debug!(
                    "Langfuse import [http]: GET {url} failed after {:?}: {e:?}",
                    started.elapsed()
                );
                CallError::Retry(SourceError::Unavailable(anyhow!(e)), None)
            })?;
            let status = response.status();
            let retry_after = retry_after(response.headers());
            log::debug!(
                "Langfuse import [http]: GET {} -> HTTP {} in {:?} (retry-after: {:?}, location: {:?})",
                url.path(),
                status.as_u16(),
                started.elapsed(),
                retry_after,
                response.headers().get(reqwest::header::LOCATION),
            );
            if status.is_redirection() {
                return Err(CallError::Fail(SourceError::InvalidRequest(format!(
                    "Langfuse redirected (HTTP {}); redirects are not followed, \
                     so set baseUrl to the API's final URL",
                    status.as_u16()
                ))));
            }
            if status.is_success() {
                let body = response
                    .text()
                    .await
                    .map_err(|e| CallError::Retry(SourceError::Unavailable(anyhow!(e)), None))?;
                log::debug!(
                    "Langfuse import [http]: {} bytes: {}",
                    body.len(),
                    body.chars().take(DEBUG_BODY_CHARS).collect::<String>()
                );
                return serde_json::from_str::<T>(&body).map_err(|e| {
                    log::debug!("Langfuse import [http]: unparseable body: {e}");
                    CallError::Fail(SourceError::Unavailable(anyhow!(
                        "Unexpected Langfuse response: {e}"
                    )))
                });
            }
            let body = response.text().await.unwrap_or_default();
            log::debug!(
                "Langfuse import [http]: error body: {}",
                body.chars().take(DEBUG_BODY_CHARS).collect::<String>()
            );
            let detail: String = body.chars().take(300).collect();
            let message = format!("Langfuse returned HTTP {}: {detail}", status.as_u16());
            Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    CallError::Fail(SourceError::Unauthorized(message))
                }
                // Self-hosted Langfuse before v4 has no v2 read endpoints.
                StatusCode::NOT_FOUND => CallError::Fail(SourceError::InvalidRequest(format!(
                    "{message} (trace imports read Langfuse's v2 API, which needs \
                     Langfuse Cloud or self-hosted Langfuse v4)"
                ))),
                StatusCode::PAYLOAD_TOO_LARGE => {
                    CallError::TooLarge(SourceError::InvalidRequest(message))
                }
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                    CallError::Fail(SourceError::InvalidRequest(message))
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    CallError::Retry(SourceError::Unavailable(anyhow!(message)), retry_after)
                }
                status if status.is_server_error() => {
                    CallError::Retry(SourceError::Unavailable(anyhow!(message)), None)
                }
                _ => CallError::Fail(SourceError::Unavailable(anyhow!(message))),
            })
        };
        attempt
            .retry(bounded_attempts(
                Duration::from_secs(2),
                Duration::from_secs(30),
                retries,
            ))
            .when(|e| matches!(e, CallError::Retry(..)))
            .adjust(|e, delay| match e {
                CallError::Retry(_, Some(wait)) => delay.map(|_| *wait),
                _ => delay,
            })
            .await
    }
}

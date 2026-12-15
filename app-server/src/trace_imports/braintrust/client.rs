//! Braintrust's REST API: `POST /btql` with SQL over a project's logs, and
//! `GET /v1/project` to resolve a project name. Auth is a bearer API key.

use std::time::Duration;

use anyhow::anyhow;
use backon::Retryable;
use chrono::{DateTime, Utc};
use reqwest::{RequestBuilder, StatusCode, Url, header::HeaderMap};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use super::rows::{Row, root_span_id};
use crate::{trace_imports::source::SourceError, utils::retry::bounded_attempts};

/// Synchronous queries time out after 30 s on Braintrust's side.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const LIST_PAGE_SIZE: u32 = 1000;
/// `LIMIT` caps rows, not bytes, and a span row holds whole LLM payloads.
/// A page Braintrust redirects (too large to return inline) is asked for
/// again at half the size.
const ROWS_PAGE_SIZE: u32 = 200;
/// `/btql` allows 20 requests a minute per org; a 429 says how long to wait.
const RETRIES: usize = 8;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
/// `GET /v1/project` pages, and the most read to resolve a name.
const PROJECT_PAGE_SIZE: usize = 100;
const MAX_PROJECT_PAGES: usize = 50;
/// Where `/btql` puts the next page's cursor; the body's `cursor` otherwise.
const CURSOR_HEADER: &str = "x-bt-cursor";

pub struct BraintrustClient {
    http: reqwest::Client,
    base_url: Url,
    api_key: String,
}

#[derive(Deserialize)]
struct Projects {
    #[serde(default)]
    objects: Vec<Project>,
}

#[derive(Deserialize)]
struct Project {
    id: Uuid,
    name: String,
}

#[derive(Deserialize)]
struct QueryResult<T> {
    #[serde(default = "Vec::new")]
    data: Vec<T>,
    #[serde(default)]
    cursor: Option<String>,
}

struct Page<T> {
    rows: Vec<T>,
    cursor: Option<String>,
}

enum CallError {
    /// Worth another attempt: a 5xx, a network failure, or rate limiting
    /// (with the delay Braintrust asked for).
    Retry(SourceError, Option<Duration>),
    Fail(SourceError),
    /// A 3xx, which isn't followed: hosted Braintrust redirects a result too
    /// large to return inline to a stored copy, and a self-hosted base URL
    /// may redirect elsewhere.
    Redirected(StatusCode),
}

impl From<CallError> for SourceError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Retry(e, _) | CallError::Fail(e) => e,
            CallError::Redirected(status) => SourceError::InvalidRequest(format!(
                "Braintrust redirected (HTTP {}); redirects are not followed, \
                 so set baseUrl to the API's final URL",
                status.as_u16()
            )),
        }
    }
}

/// A SQL string literal, quoted as Braintrust's own CLI quotes them.
fn sql_string(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// A timestamp literal; `/btql` reads it as UTC.
fn sql_time(time: DateTime<Utc>) -> String {
    sql_string(&time.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// Ids are inlined into the query, so only plain ones are accepted: hex
/// (current SDKs), UUIDs (older ones) and similar custom ids.
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn cursor(headers: &HeaderMap, body: Option<String>) -> Option<String> {
    headers
        .get(CURSOR_HEADER)
        .and_then(|cursor| cursor.to_str().ok())
        .map(str::to_string)
        .or(body)
        .filter(|cursor| !cursor.is_empty())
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

impl BraintrustClient {
    pub fn new(http: reqwest::Client, mut base_url: Url, api_key: String) -> Self {
        // `Url::join` replaces the last segment of a base without a trailing
        // slash, which would drop a data plane URL's path prefix.
        if !base_url.path().ends_with('/') {
            base_url.set_path(&format!("{}/", base_url.path()));
        }
        Self {
            http,
            base_url,
            api_key,
        }
    }

    /// The id of the project named `name`, in `org_name` when the key's user
    /// belongs to several organizations. Reads every page of the list: a
    /// second project with the name, in another organization, makes the name
    /// ambiguous.
    pub async fn find_project(
        &self,
        name: &str,
        org_name: Option<&str>,
    ) -> Result<Uuid, SourceError> {
        let mut matches: Vec<Uuid> = Vec::new();
        let mut after: Option<Uuid> = None;
        for _ in 0..MAX_PROJECT_PAGES {
            let mut query = vec![
                ("project_name", name.to_string()),
                ("limit", PROJECT_PAGE_SIZE.to_string()),
            ];
            query.extend(org_name.map(|org| ("org_name", org.to_string())));
            query.extend(after.map(|id| ("starting_after", id.to_string())));
            let (page, _): (Projects, _) =
                self.call(|| self.get("v1/project").query(&query)).await?;
            let full = page.objects.len() >= PROJECT_PAGE_SIZE;
            after = page.objects.last().map(|project| project.id);
            matches.extend(
                page.objects
                    .into_iter()
                    .filter(|project| project.name == name)
                    .map(|project| project.id),
            );
            if matches.len() > 1 {
                return Err(SourceError::InvalidRequest(format!(
                    "Several Braintrust projects are named \"{name}\"; set orgName or projectId"
                )));
            }
            if !full {
                return matches.pop().ok_or_else(|| {
                    SourceError::NotFound(format!("Braintrust project \"{name}\" not found"))
                });
            }
        }
        Err(SourceError::InvalidRequest(format!(
            "Too many Braintrust projects match \"{name}\"; set projectId"
        )))
    }

    /// Root spans (= traces) of the project logged at or after `since`.
    pub async fn count_traces(
        &self,
        project_id: Uuid,
        since: DateTime<Utc>,
    ) -> Result<Option<u64>, SourceError> {
        let sql = format!(
            "SELECT count(*) AS traces FROM project_logs({}) WHERE is_root AND created >= {}",
            sql_string(&project_id.to_string()),
            sql_time(since),
        );
        let page: Page<Value> = self.query(&sql).await?;
        Ok(page.rows.first().and_then(|row| match row.get("traces")? {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }))
    }

    /// One page of root span ids, newest first. Ids that can't be queried
    /// back are left out.
    pub async fn list_traces(
        &self,
        project_id: Uuid,
        since: DateTime<Utc>,
        cursor: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), SourceError> {
        let mut sql = format!(
            "SELECT root_span_id FROM project_logs({}) WHERE is_root AND created >= {} \
             ORDER BY _pagination_key DESC LIMIT {LIST_PAGE_SIZE}",
            sql_string(&project_id.to_string()),
            sql_time(since),
        );
        if let Some(cursor) = cursor {
            sql.push_str(&format!(" OFFSET {}", sql_string(cursor)));
        }
        let page: Page<Row> = self.query(&sql).await?;
        let mut ids: Vec<String> = Vec::with_capacity(page.rows.len());
        for row in &page.rows {
            match root_span_id(row) {
                Some(id) if is_plain_id(id) => {
                    if !ids.iter().any(|seen| seen == id) {
                        ids.push(id.to_string());
                    }
                }
                Some(id) => log::warn!("Braintrust import: skipping trace with id {id:?}"),
                None => {}
            }
        }
        // An empty page ends the listing even if it carries a cursor.
        let next = page.cursor.filter(|_| !page.rows.is_empty());
        Ok((ids, next))
    }

    /// Every span row of the given traces, failing once there are more than
    /// `max_rows`.
    pub async fn trace_rows(
        &self,
        project_id: Uuid,
        root_span_ids: &[String],
        max_rows: usize,
    ) -> Result<Vec<Row>, SourceError> {
        if let Some(id) = root_span_ids.iter().find(|id| !is_plain_id(id)) {
            return Err(SourceError::InvalidRequest(format!(
                "Not a Braintrust trace id: {id:?}"
            )));
        }
        let ids = root_span_ids
            .iter()
            .map(|id| sql_string(id))
            .collect::<Vec<_>>()
            .join(", ");
        let base = format!(
            "SELECT * FROM project_logs({}) WHERE root_span_id IN ({ids}) \
             ORDER BY _pagination_key ASC",
            sql_string(&project_id.to_string()),
        );
        let mut rows: Vec<Row> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut page_size = ROWS_PAGE_SIZE;
        loop {
            let mut sql = format!("{base} LIMIT {page_size}");
            if let Some(cursor) = &cursor {
                sql.push_str(&format!(" OFFSET {}", sql_string(cursor)));
            }
            let page: Page<Row> = match self.query(&sql).await {
                Ok(page) => page,
                Err(CallError::Redirected(_)) if page_size > 1 => {
                    page_size /= 2;
                    continue;
                }
                Err(CallError::Redirected(status)) => {
                    return Err(SourceError::InvalidRequest(format!(
                        "Braintrust redirected even a single span (HTTP {}), as it does \
                         for a result too large to return inline; redirects are not followed",
                        status.as_u16()
                    )));
                }
                Err(e) => return Err(e.into()),
            };
            let done = page.rows.is_empty();
            rows.extend(page.rows);
            if rows.len() > max_rows {
                return Err(SourceError::InvalidRequest(format!(
                    "The trace has more than {max_rows} spans"
                )));
            }
            cursor = page.cursor;
            if done || cursor.is_none() {
                return Ok(rows);
            }
        }
    }

    async fn query<T: DeserializeOwned>(&self, sql: &str) -> Result<Page<T>, CallError> {
        let body = json!({"query": sql, "fmt": "json"});
        let (result, headers): (QueryResult<T>, HeaderMap) =
            self.call(|| self.post("btql").json(&body)).await?;
        Ok(Page {
            rows: result.data,
            cursor: cursor(&headers, result.cursor),
        })
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.authorized(self.http.get(self.url(path)))
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.authorized(self.http.post(self.url(path)))
    }

    fn url(&self, path: &str) -> Url {
        // `path` is a relative literal, so it always joins.
        self.base_url
            .join(path)
            .unwrap_or_else(|_| self.base_url.clone())
    }

    fn authorized(&self, request: RequestBuilder) -> RequestBuilder {
        request
            .timeout(REQUEST_TIMEOUT)
            .bearer_auth(&self.api_key)
            .header(reqwest::header::ACCEPT_ENCODING, "gzip")
    }

    /// Sends the request, retrying rate limits (after Braintrust's
    /// `Retry-After`), 5xx and network failures with backoff. Returns the
    /// body and the headers of the response.
    async fn call<T: DeserializeOwned>(
        &self,
        request: impl Fn() -> RequestBuilder,
    ) -> Result<(T, HeaderMap), CallError> {
        let attempt = || async {
            let response = request()
                .send()
                .await
                .map_err(|e| CallError::Retry(SourceError::Unavailable(anyhow!(e)), None))?;
            let status = response.status();
            let headers = response.headers().clone();
            if status.is_redirection() {
                return Err(CallError::Redirected(status));
            }
            if status.is_success() {
                return response
                    .json::<T>()
                    .await
                    .map(|body| (body, headers))
                    .map_err(|e| {
                        CallError::Fail(SourceError::Unavailable(anyhow!(
                            "Unexpected Braintrust response: {e}"
                        )))
                    });
            }
            let body = response.text().await.unwrap_or_default();
            let detail: String = body.chars().take(300).collect();
            let message = format!("Braintrust returned HTTP {}: {detail}", status.as_u16());
            Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    CallError::Fail(SourceError::Unauthorized(message))
                }
                StatusCode::NOT_FOUND => CallError::Fail(SourceError::NotFound(message)),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                    CallError::Fail(SourceError::InvalidRequest(message))
                }
                StatusCode::TOO_MANY_REQUESTS => CallError::Retry(
                    SourceError::Unavailable(anyhow!(message)),
                    retry_after(&headers),
                ),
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
                RETRIES,
            ))
            .when(|e| matches!(e, CallError::Retry(..)))
            .adjust(|e, delay| match e {
                CallError::Retry(_, Some(wait)) => delay.map(|_| *wait),
                _ => delay,
            })
            .await
    }
}

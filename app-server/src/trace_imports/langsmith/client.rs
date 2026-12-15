//! LangSmith's REST API, the v2 query endpoints (v1 run queries are
//! deprecated). Auth is the `x-api-key` header, plus `X-Tenant-Id` for an
//! organization-scoped key.

use std::time::Duration;

use anyhow::anyhow;
use backon::Retryable;
use chrono::{DateTime, SecondsFormat, Utc};
use reqwest::{RequestBuilder, StatusCode, Url};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::runs::Run;
use crate::{trace_imports::source::SourceError, utils::retry::bounded_attempts};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest page `POST /api/v2/runs/query` serves.
const LIST_PAGE_SIZE: u32 = 1000;
/// The largest page `GET /api/v2/traces/{id}/runs` serves.
const TRACE_PAGE_SIZE: u32 = 100;
const RETRIES: usize = 5;
const MAX_START_SLACK_DAYS: i64 = 1;
/// Run fields a trace is converted from.
const RUN_SELECTS: [&str; 17] = [
    "ID",
    "NAME",
    "RUN_TYPE",
    "START_TIME",
    "END_TIME",
    "ERROR",
    "EXTRA",
    "METADATA",
    "INPUTS",
    "OUTPUTS",
    "PARENT_RUN_IDS",
    "DOTTED_ORDER",
    "TAGS",
    "THREAD_ID",
    "PROMPT_TOKENS",
    "COMPLETION_TOKENS",
    "TOTAL_TOKENS",
];

pub struct LangSmithClient {
    http: reqwest::Client,
    base_url: Url,
    api_key: String,
    workspace_id: Option<String>,
}

#[derive(Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Session {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct RunId {
    id: String,
}

enum CallError {
    /// Worth another attempt: rate limiting, a 5xx, a network failure.
    Retry(SourceError),
    Fail(SourceError),
}

impl From<CallError> for SourceError {
    fn from(error: CallError) -> Self {
        match error {
            CallError::Retry(e) | CallError::Fail(e) => e,
        }
    }
}

fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Micros, true)
}

impl LangSmithClient {
    pub fn new(
        http: reqwest::Client,
        mut base_url: Url,
        api_key: String,
        workspace_id: Option<String>,
    ) -> Self {
        // Self-hosted endpoints are documented (and set for the SDK) as the
        // host plus `/api/v1`; request paths start at the API root. The
        // trailing slash keeps `Url::join` from replacing a path prefix's
        // last segment.
        let path = base_url.path().trim_end_matches('/');
        let root = path
            .strip_suffix("/api/v1")
            .or_else(|| path.strip_suffix("/api"))
            .unwrap_or(path);
        base_url.set_path(&format!("{root}/"));
        Self {
            http,
            base_url,
            api_key,
            workspace_id,
        }
    }

    /// The id of the tracing project named `name`.
    pub async fn find_project(&self, name: &str) -> Result<String, SourceError> {
        let page: Page<Session> = self
            .call(|| {
                self.get("api/v2/sessions")
                    .query(&[("name", name), ("page_size", "100")])
            })
            .await?;
        page.items
            .into_iter()
            .find(|session| session.name == name)
            .map(|session| session.id)
            .ok_or_else(|| SourceError::NotFound(format!("LangSmith project \"{name}\" not found")))
    }

    /// Root runs of the project started at or after `since`.
    pub async fn count_traces(
        &self,
        project_id: &str,
        since: DateTime<Utc>,
    ) -> Result<Option<u64>, SourceError> {
        let body = json!({
            "session": [project_id],
            "is_root": true,
            "start_time": rfc3339(since),
            "select": ["run_count"],
        });
        let stats: Value = self
            .call(|| self.post("api/v1/runs/stats").json(&body))
            .await?;
        Ok(stats.get("run_count").and_then(Value::as_u64))
    }

    /// One page of root run ids (= trace ids), newest first.
    pub async fn list_traces(
        &self,
        project_id: &str,
        since: DateTime<Utc>,
        cursor: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), SourceError> {
        let mut body = json!({
            "project_ids": [project_id],
            "is_root": true,
            "min_start_time": rfc3339(since),
            "page_size": LIST_PAGE_SIZE,
            "selects": ["ID"],
        });
        if let Some(cursor) = cursor {
            body["cursor"] = json!(cursor);
        }
        let page: Page<RunId> = self
            .call(|| self.post("api/v2/runs/query").json(&body))
            .await?;
        Ok((
            page.items.into_iter().map(|run| run.id).collect(),
            page.next_cursor,
        ))
    }

    /// Every run of the trace. Runs started before `since` are not searched:
    /// the endpoint looks back one day by default, and a trace's runs start
    /// no earlier than its root. It takes `min_start_time` only together with
    /// `max_start_time`, and every page must repeat the same window. The upper
    /// bound has slack because run times come from the traced application's
    /// clock, which may run ahead of ours.
    pub async fn trace_runs(
        &self,
        project_id: &str,
        trace_id: &str,
        since: DateTime<Utc>,
        max_runs: usize,
    ) -> Result<Vec<Run>, SourceError> {
        let path = format!("api/v2/traces/{trace_id}/runs");
        let mut query: Vec<(&str, String)> = vec![
            ("project_id", project_id.to_string()),
            ("min_start_time", rfc3339(since)),
            (
                "max_start_time",
                rfc3339(Utc::now() + chrono::Duration::days(MAX_START_SLACK_DAYS)),
            ),
            ("page_size", TRACE_PAGE_SIZE.to_string()),
        ];
        query.extend(
            RUN_SELECTS
                .iter()
                .map(|field| ("selects", field.to_string())),
        );

        let mut runs: Vec<Run> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let page: Page<Run> = self
                .call(|| {
                    let request = self.get(&path).query(&query);
                    match &cursor {
                        Some(cursor) => request.query(&[("cursor", cursor)]),
                        None => request,
                    }
                })
                .await?;
            runs.extend(page.items);
            if runs.len() > max_runs {
                return Err(SourceError::InvalidRequest(format!(
                    "The trace has more than {max_runs} runs"
                )));
            }
            cursor = page.next_cursor;
            if cursor.is_none() {
                return Ok(runs);
            }
        }
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.authorized(self.http.get(self.url(path)))
    }

    fn post(&self, path: &str) -> RequestBuilder {
        self.authorized(self.http.post(self.url(path)))
    }

    fn url(&self, path: &str) -> Url {
        // `path` is a relative literal (plus a trace UUID), so it always joins.
        self.base_url
            .join(path)
            .unwrap_or_else(|_| self.base_url.clone())
    }

    fn authorized(&self, request: RequestBuilder) -> RequestBuilder {
        let request = request
            .timeout(REQUEST_TIMEOUT)
            .header("x-api-key", &self.api_key);
        match &self.workspace_id {
            Some(workspace_id) => request.header("X-Tenant-Id", workspace_id),
            None => request,
        }
    }

    /// Sends the request, retrying rate limits, 5xx and network failures
    /// with backoff.
    async fn call<T: DeserializeOwned>(
        &self,
        request: impl Fn() -> RequestBuilder,
    ) -> Result<T, SourceError> {
        let attempt = || async {
            let response = request()
                .send()
                .await
                .map_err(|e| CallError::Retry(SourceError::Unavailable(anyhow!(e))))?;
            let status = response.status();
            if status.is_redirection() {
                // Not followed (see `langsmith::build`), so it's the base URL
                // that needs fixing.
                return Err(CallError::Fail(SourceError::InvalidRequest(format!(
                    "LangSmith redirected (HTTP {}); redirects are not followed, \
                     so set baseUrl to the API's final URL",
                    status.as_u16()
                ))));
            }
            if status.is_success() {
                // Reading the body can still time out or drop; only parsing
                // it is final.
                let body = response
                    .bytes()
                    .await
                    .map_err(|e| CallError::Retry(SourceError::Unavailable(anyhow!(e))))?;
                return serde_json::from_slice::<T>(&body).map_err(|e| {
                    CallError::Fail(SourceError::Unavailable(anyhow!(
                        "Unexpected LangSmith response: {e}"
                    )))
                });
            }
            let body = response.text().await.unwrap_or_default();
            let detail: String = body.chars().take(300).collect();
            let message = format!("LangSmith returned HTTP {}: {detail}", status.as_u16());
            Err(match status {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    CallError::Fail(SourceError::Unauthorized(message))
                }
                StatusCode::NOT_FOUND => CallError::Fail(SourceError::NotFound(message)),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
                    CallError::Fail(SourceError::InvalidRequest(message))
                }
                status if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() => {
                    CallError::Retry(SourceError::Unavailable(anyhow!(message)))
                }
                _ => CallError::Fail(SourceError::Unavailable(anyhow!(message))),
            })
        };
        attempt
            .retry(bounded_attempts(
                Duration::from_secs(1),
                Duration::from_secs(20),
                RETRIES,
            ))
            .when(|e| matches!(e, CallError::Retry(_)))
            .await
            .map_err(SourceError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_start_at_the_api_root() {
        let url = |base: &str| {
            LangSmithClient::new(
                reqwest::Client::new(),
                Url::parse(base).unwrap(),
                "key".to_string(),
                None,
            )
            .url("api/v2/sessions")
            .to_string()
        };
        for base in [
            "https://ls.example.com",
            "https://ls.example.com/",
            "https://ls.example.com/api",
            "https://ls.example.com/api/v1",
            "https://ls.example.com/api/v1/",
        ] {
            assert_eq!(
                url(base),
                "https://ls.example.com/api/v2/sessions",
                "{base}"
            );
        }
        assert_eq!(
            url("https://example.com/langsmith/api/v1"),
            "https://example.com/langsmith/api/v2/sessions"
        );
    }
}

use std::{collections::HashMap, sync::Arc, time::Duration};

use actix_limitation::{Error as LimiterError, Limiter};
use actix_web::{HttpRequest, HttpResponse, post, web};
use opentelemetry::{
    global,
    trace::{Tracer, mark_span_as_active},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[cfg(feature = "signals")]
use crate::signals::private::sql_analysis::routes::{
    AnalysisMode, SqlContext, handle_signal_analysis,
};
use crate::{
    access_policy::{self, Actor},
    audit,
    cache::{Cache, CacheTrait, keys::SQL_RATE_LIMIT_CACHE_KEY},
    db::{DB, project_api_keys::ProjectApiKey},
    query_engine::QueryEngine,
    routes::types::ResponseResult,
    sql::{self, ClickhouseReadonlyClient, SqlQuerySource},
};

/// Per-project SQL rate limiter, mirroring the ingestion limiter
/// (`traces/rate_limit.rs`): a shared `actix_limitation::Limiter` carries
/// the global default limit, and a per-project override N stored out-of-band
/// in cache (`sql_rate_limit:{project_id}`, set via valkey-cli) swaps in an
/// ad-hoc limiter with the same period. Only N is overridable; the period is
/// global. Built in main.rs when `Feature::RateLimiter` is enabled.
pub struct SqlRateLimiter {
    default_limiter: Limiter,
    redis_url: String,
    period_secs: u64,
}

impl SqlRateLimiter {
    pub fn new(default_limiter: Limiter, redis_url: String, period_secs: u64) -> Self {
        Self {
            default_limiter,
            redis_url,
            period_secs,
        }
    }

    /// Fail-open like the rest of the limiter: cache/builder errors fall back
    /// to the default limiter.
    async fn limiter_for_project(&self, cache: &Cache, project_id: Uuid) -> Limiter {
        let limit = match cache
            .get::<usize>(&format!("{SQL_RATE_LIMIT_CACHE_KEY}:{project_id}"))
            .await
        {
            Ok(limit) => limit,
            Err(e) => {
                log::error!("Failed to read SQL rate limit override, using default: {e:?}");
                None
            }
        };
        let Some(limit) = limit else {
            return self.default_limiter.clone();
        };
        match Limiter::builder(&self.redis_url)
            .limit(limit)
            .period(Duration::from_secs(self.period_secs))
            .build()
        {
            Ok(limiter) => limiter,
            Err(e) => {
                log::error!("Failed to build override SQL rate limiter, using default: {e:?}");
                self.default_limiter.clone()
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlQueryRequest {
    pub query: String,
    #[serde(default)]
    pub parameters: HashMap<String, Value>,
    /// What a query that calls `signal()` does with traces it has no answers for: `plan`
    /// (default) answers `409 analysis_required` with the counts, `run` analyzes them, and
    /// `skip` reads only the saved answers.
    #[cfg(feature = "signals")]
    #[serde(default = "AnalysisMode::plan")]
    pub signal_analysis: AnalysisMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlQueryResponse {
    pub data: Vec<serde_json::Value>,
}

#[post("query")]
pub async fn execute_sql_query(
    http_req: HttpRequest,
    req: web::Json<SqlQueryRequest>,
    project_api_key: ProjectApiKey,
    limiter: Option<web::Data<SqlRateLimiter>>,
    db: web::Data<DB>,
    clickhouse_ro: web::Data<Option<Arc<ClickhouseReadonlyClient>>>,
    query_engine: web::Data<Arc<QueryEngine>>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    handle_sql_query(
        &http_req,
        project_api_key.project_id,
        Actor::ApiKey,
        req,
        limiter,
        db,
        clickhouse_ro,
        query_engine,
        cache,
    )
    .await
}

/// Shared handler body for `/v1/sql/query` and its CLI twin `/v1/cli/sql/query`.
/// Both surfaces differ only in how they authenticate and resolve `project_id`
/// and `actor`; everything after that — per-project rate limiting (shared
/// `ratelimit:<id>` key, fail-open), the access policy, the query span, and the
/// response shape — lives here so the two endpoints can't drift. Rate limiting
/// is inline (not scope middleware) because `project_id` is only known after
/// the auth extractor runs. The audit middleware logs the request as `sql.query`;
/// the query text and tables are added here.
#[allow(clippy::too_many_arguments)]
pub async fn handle_sql_query(
    http_req: &HttpRequest,
    project_id: Uuid,
    actor: Actor,
    req: web::Json<SqlQueryRequest>,
    limiter: Option<web::Data<SqlRateLimiter>>,
    db: web::Data<DB>,
    clickhouse_ro: web::Data<Option<Arc<ClickhouseReadonlyClient>>>,
    query_engine: web::Data<Arc<QueryEngine>>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    audit::metadata(http_req, "query", req.query.clone());
    if let Some(limiter) = limiter.as_ref() {
        let limiter = limiter
            .limiter_for_project(cache.get_ref(), project_id)
            .await;
        match limiter.count(format!("ratelimit:{project_id}")).await {
            Ok(_) => {}
            Err(LimiterError::LimitExceeded(_)) => {
                return Ok(HttpResponse::TooManyRequests().finish());
            }
            Err(e) => log::error!("SQL rate limiter error, allowing request: {e:?}"),
        }
    }

    let SqlQueryRequest {
        query,
        parameters,
        #[cfg(feature = "signals")]
        signal_analysis,
    } = req.into_inner();

    let tracer = global::tracer("tracer");
    let span = tracer.start("api_sql_query");
    let _guard = mark_span_as_active(span);

    let db = db.into_inner();
    let cache = cache.into_inner();
    let policy =
        access_policy::for_actor_or_masked(&actor, project_id, db.clone(), cache.clone()).await;

    match clickhouse_ro.as_ref() {
        Some(ro_client) => {
            #[cfg(feature = "signals")]
            {
                let ctx = SqlContext {
                    project_id,
                    query: query.clone(),
                    parameters: parameters.clone(),
                    policy: policy.clone(),
                    source: SqlQuerySource::Public,
                    clickhouse_ro: ro_client.clone(),
                    query_engine: query_engine.get_ref().clone(),
                    db: db.clone(),
                    cache: cache.clone(),
                };
                if let Some(response) =
                    handle_signal_analysis(http_req, ctx, Some(signal_analysis)).await?
                {
                    return Ok(response);
                }
            }
            match sql::run_sql_query(
                query,
                project_id,
                parameters,
                SqlQuerySource::Public,
                policy,
                ro_client.clone(),
                query_engine.into_inner().as_ref().clone(),
                db,
                cache,
            )
            .await
            {
                Ok(output) => {
                    audit::metadata(http_req, "tables", output.tables);
                    Ok(HttpResponse::Ok().json(SqlQueryResponse { data: output.rows }))
                }
                Err(e) => Err(e.into()),
            }
        }
        None => Err(anyhow::anyhow!("ClickHouse read-only client is not configured.").into()),
    }
}

#[cfg(all(test, feature = "signals"))]
mod tests {
    use super::*;

    fn mode(body: &str) -> AnalysisMode {
        serde_json::from_str::<SqlQueryRequest>(body)
            .unwrap()
            .signal_analysis
    }

    #[test]
    fn a_caller_that_did_not_choose_gets_the_plan() {
        assert_eq!(mode(r#"{"query": "SELECT 1"}"#), AnalysisMode::Plan);
        assert_eq!(
            mode(r#"{"query": "SELECT 1", "signalAnalysis": "skip"}"#),
            AnalysisMode::Skip
        );
        assert_eq!(
            mode(r#"{"query": "SELECT 1", "signalAnalysis": "run"}"#),
            AnalysisMode::Run
        );
        assert!(
            serde_json::from_str::<SqlQueryRequest>(
                r#"{"query": "SELECT 1", "signalAnalysis": "yes"}"#
            )
            .is_err()
        );
    }
}

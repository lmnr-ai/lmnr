use std::{collections::HashMap, sync::Arc};

use actix_web::{HttpRequest, HttpResponse, post, web};
use opentelemetry::{
    KeyValue, global,
    trace::{Span as OtelSpanTrait, Tracer, mark_span_as_active},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    access_policy::{self, Actor},
    cache::Cache,
    db::DB,
    query_engine::{QueryEngine, QueryEngineValidationResult},
    sql::{self, ClickhouseReadonlyClient, SqlQuerySource},
};

use super::ResponseResult;
#[cfg(feature = "signals")]
use crate::signals::private::sql_analysis::routes::{
    AnalysisMode, SqlContext, handle_signal_analysis,
};

/// `actor` is mandatory: this route is only reachable from the frontend
/// server, which always knows who is reading. A missing actor is a bug in a
/// caller, not an anonymous reader, so it is a 400 rather than a fallback.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlQueryRequest {
    pub query: String,
    #[serde(default)]
    pub parameters: HashMap<String, Value>,
    pub actor: Actor,
    /// What a query that calls `signal()` does. Only the SQL editor sends it; without it, as
    /// from dashboards and custom columns, `signal()` is refused.
    #[cfg(feature = "signals")]
    #[serde(default)]
    pub signal_analysis: Option<AnalysisMode>,
}

/// The validated SQL embeds the policy, so validation needs the actor too
/// (export jobs run the validated text elsewhere).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlValidateRequest {
    pub query: String,
    pub actor: Actor,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlValidateResponse {
    pub success: bool,
    pub validated_query: Option<String>,
    pub error: Option<String>,
}

/// Allowlisted tables a query read (comma-separated), for the caller's `sql.query` audit event.
const TABLES_HEADER: &str = "x-laminar-sql-tables";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlToJsonRequest {
    pub sql: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlToJsonResponse {
    pub success: bool,
    pub query_structure: Option<crate::query_engine::types::QueryStructure>,
    pub error: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonToSqlRequest {
    pub query_structure: crate::query_engine::types::QueryStructure,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonToSqlResponse {
    pub success: bool,
    pub sql: Option<String>,
    pub error: Option<String>,
}

#[post("sql/query")]
pub async fn execute_sql_query(
    #[cfg_attr(not(feature = "signals"), allow(unused_variables))] http_req: HttpRequest,
    req: web::Json<SqlQueryRequest>,
    path: web::Path<Uuid>,
    clickhouse_ro: web::Data<Option<Arc<ClickhouseReadonlyClient>>>,
    query_engine: web::Data<Arc<QueryEngine>>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    let project_id = path.into_inner();
    let SqlQueryRequest {
        query,
        parameters,
        actor,
        #[cfg(feature = "signals")]
        signal_analysis,
    } = req.into_inner();

    let tracer = global::tracer("app-server");
    let mut span = tracer.start("frontend_sql_query");
    span.set_attribute(KeyValue::new("project_id", project_id.to_string()));
    if let Some(attribute) = sql::query_span_attribute(&query) {
        span.set_attribute(attribute);
    }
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
                    source: SqlQuerySource::Internal,
                    clickhouse_ro: ro_client.clone(),
                    query_engine: query_engine.get_ref().clone(),
                    db: db.clone(),
                    cache: cache.clone(),
                };
                if let Some(response) =
                    handle_signal_analysis(&http_req, ctx, signal_analysis).await?
                {
                    return Ok(response);
                }
            }
            match sql::run_sql_query(
                query,
                project_id,
                parameters,
                SqlQuerySource::Internal,
                policy,
                ro_client.clone(),
                query_engine.into_inner().as_ref().clone(),
                db,
                cache,
            )
            .await
            {
                Ok(output) => Ok(HttpResponse::Ok()
                    .insert_header((TABLES_HEADER, output.tables.join(",")))
                    .json(output.rows)),
                Err(e) => Err(e.into()),
            }
        }
        None => Err(anyhow::anyhow!("ClickHouse client is not configured.").into()),
    }
}

#[post("sql/validate")]
pub async fn validate_sql_query(
    req: web::Json<SqlValidateRequest>,
    path: web::Path<Uuid>,
    query_engine: web::Data<Arc<QueryEngine>>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    let project_id = path.into_inner();
    let SqlValidateRequest { query, actor } = req.into_inner();
    let policy =
        access_policy::for_actor_or_masked(&actor, project_id, db.into_inner(), cache.into_inner())
            .await;

    match query_engine
        .into_inner()
        .as_ref()
        .validate_query(query, project_id, &policy)
        .await
    {
        Ok(validation_result) => {
            let response = match validation_result {
                QueryEngineValidationResult::Success {
                    validated_query, ..
                } => SqlValidateResponse {
                    success: true,
                    validated_query: Some(validated_query),
                    error: None,
                },
                QueryEngineValidationResult::Error { error } => SqlValidateResponse {
                    success: false,
                    validated_query: None,
                    error: Some(error),
                },
            };
            Ok(HttpResponse::Ok().json(response))
        }
        Err(e) => Err(e.into()),
    }
}

#[post("sql/to-json")]
pub async fn sql_to_json(
    req: web::Json<SqlToJsonRequest>,
    query_engine: web::Data<Arc<QueryEngine>>,
) -> ResponseResult {
    let SqlToJsonRequest { sql } = req.into_inner();

    match query_engine.into_inner().as_ref().sql_to_json(sql).await {
        Ok(query_structure) => {
            let response = SqlToJsonResponse {
                success: true,
                query_structure: Some(query_structure),
                error: None,
            };
            Ok(HttpResponse::Ok().json(response))
        }
        Err(e) => {
            let response = SqlToJsonResponse {
                success: false,
                query_structure: None,
                error: Some(e.to_string()),
            };
            Ok(HttpResponse::Ok().json(response))
        }
    }
}

#[post("sql/from-json")]
pub async fn json_to_sql(
    req: web::Json<JsonToSqlRequest>,
    query_engine: web::Data<Arc<QueryEngine>>,
) -> ResponseResult {
    let JsonToSqlRequest { query_structure } = req.into_inner();

    match query_engine
        .into_inner()
        .as_ref()
        .json_to_sql(query_structure)
        .await
    {
        Ok(sql) => {
            let response = JsonToSqlResponse {
                success: true,
                sql: Some(sql),
                error: None,
            };
            Ok(HttpResponse::Ok().json(response))
        }
        Err(e) => {
            let response = JsonToSqlResponse {
                success: false,
                sql: None,
                error: Some(e.to_string()),
            };
            Ok(HttpResponse::Ok().json(response))
        }
    }
}

#[cfg(all(test, feature = "signals"))]
mod tests {
    use super::*;

    #[test]
    fn app_queries_send_no_mode_unless_the_editor_asks() {
        let request: SqlQueryRequest =
            serde_json::from_str(r#"{"query": "SELECT 1", "actor": {"type": "shared"}}"#).unwrap();
        assert_eq!(request.signal_analysis, None);
        let request: SqlQueryRequest = serde_json::from_str(
            r#"{"query": "SELECT 1", "actor": {"type": "shared"}, "signalAnalysis": "run"}"#,
        )
        .unwrap();
        assert_eq!(request.signal_analysis, Some(AnalysisMode::Run));
    }
}

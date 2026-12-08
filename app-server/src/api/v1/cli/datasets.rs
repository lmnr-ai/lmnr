use std::sync::Arc;

use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post, web};

use crate::{
    api::v1::datasets::{
        CreateDatapointsRequest, DatasetNameRequest, GetDatapointsRequestParams,
        GetDatasetsRequest, create_datapoints_response, handlers, target_datapoints,
    },
    auth::{Auth, require},
    cache::Cache,
    datasets::service,
    db::{self, DB},
    query_engine::QueryEngine,
    routes::{PaginatedResponse, types::ResponseResult},
    sql::ClickhouseReadonlyClient,
};

// CLI user-token twins of the `/v1/datasets` handlers. Thin: same request types
// and the same `datasets::service` functions as the project-API-key handlers;
// only the surface (CLI user token) differs.

#[post("/datasets")]
pub async fn create_dataset(
    req: HttpRequest,
    auth: Auth<require::DatasetsWrite>,
    body: web::Json<DatasetNameRequest>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    Ok(handlers::create(&req, &db, auth.project_id, body.into_inner()).await)
}

#[get("/datasets/{dataset_id}")]
pub async fn get_dataset(
    auth: Auth<require::DatasetsRead>,
    path: web::Path<uuid::Uuid>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    Ok(handlers::get(&db, auth.project_id, path.into_inner()).await)
}

#[patch("/datasets/{dataset_id}")]
pub async fn update_dataset(
    req: HttpRequest,
    auth: Auth<require::DatasetsWrite>,
    path: web::Path<uuid::Uuid>,
    body: web::Json<DatasetNameRequest>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    Ok(handlers::update(
        &req,
        &db,
        auth.project_id,
        path.into_inner(),
        body.into_inner(),
    )
    .await)
}

#[delete("/datasets/{dataset_id}")]
pub async fn delete_dataset(
    req: HttpRequest,
    auth: Auth<require::DatasetsWrite>,
    path: web::Path<uuid::Uuid>,
    db: web::Data<DB>,
    clickhouse: web::Data<clickhouse::Client>,
) -> actix_web::Result<HttpResponse> {
    Ok(handlers::delete(&req, &db, &clickhouse, auth.project_id, path.into_inner()).await)
}

/// `GET /v1/cli/datasets`
#[get("/datasets")]
pub async fn get_datasets(
    auth: Auth<require::DatasetsRead>,
    req: web::Query<GetDatasetsRequest>,
    db: web::Data<DB>,
) -> ResponseResult {
    let db = db.into_inner();
    let request = req.into_inner();
    let datasets =
        db::datasets::get_datasets(&db.pool, auth.project_id, request.id, request.name).await?;

    Ok(HttpResponse::Ok().json(datasets))
}

/// `GET /v1/cli/datasets/datapoints`
#[get("/datasets/datapoints")]
pub async fn get_datapoints(
    auth: Auth<require::DatasetsRead>,
    params: web::Query<GetDatapointsRequestParams>,
    db: web::Data<DB>,
    clickhouse_ro: web::Data<Option<Arc<ClickhouseReadonlyClient>>>,
    query_engine: web::Data<Arc<QueryEngine>>,
    http_client: web::Data<reqwest::Client>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    let clickhouse_ro = match clickhouse_ro.as_ref() {
        Some(client) => client.clone(),
        None => {
            return Ok(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "ClickHouse read-only client is not configured"
            })));
        }
    };
    let query = params.into_inner();
    if query.limit <= 0 || query.limit > 1_000 || query.offset < 0 {
        return Ok(HttpResponse::BadRequest().json(serde_json::json!({
            "error": "limit must be between 1 and 1000 and offset must be non-negative"
        })));
    }

    match service::fetch_datapoints_page(
        auth.project_id,
        query.dataset,
        query.limit,
        query.offset,
        clickhouse_ro,
        query_engine.into_inner().as_ref().clone(),
        http_client.into_inner(),
        db.into_inner(),
        cache.into_inner(),
    )
    .await?
    {
        Some((items, total_count)) => Ok(HttpResponse::Ok().json(PaginatedResponse {
            total_count,
            items,
            any_in_project: total_count > 0,
        })),
        None => Ok(HttpResponse::NotFound().json(serde_json::json!({
            "error": "Dataset not found"
        }))),
    }
}

/// `POST /v1/cli/datasets/datapoints`
#[post("/datasets/datapoints")]
pub async fn create_datapoints(
    req: HttpRequest,
    auth: Auth<require::DatasetsWrite>,
    body: web::Json<CreateDatapointsRequest>,
    db: web::Data<DB>,
    clickhouse: web::Data<clickhouse::Client>,
) -> ResponseResult {
    let request = body.into_inner();

    let outcome = service::create_datapoints(
        auth.project_id,
        request.dataset,
        request.datapoints,
        request.create_dataset,
        db.into_inner(),
        clickhouse.into_inner().as_ref().clone(),
    )
    .await?;

    target_datapoints(&req, &outcome).await;
    Ok(create_datapoints_response(outcome))
}

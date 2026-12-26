use std::sync::Arc;

use actix_web::{HttpResponse, post, web};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    auth::cli_user::CliProjectAuth,
    cache::Cache,
    db::DB,
    features::{Feature, is_feature_enabled},
    mq::{MessageQueue, stream::StreamPublisher},
    routes::types::ResponseResult,
    trace_imports::{atif::upload::upload_trajectories, sink::IngestContext},
    utils::limits::get_workspace_bytes_limit_exceeded,
};

#[derive(Deserialize)]
pub struct UploadTrajectoriesRequest {
    /// ATIF files: a v1 document as JSON, the records of a v2 file as an array,
    /// or either one's text.
    trajectories: Vec<Value>,
}

/// `POST /v1/cli/trajectories`. Answers 200 with a result per trajectory, whose
/// `index` is its file's position in the request: a bad or already stored one doesn't
/// fail the request.
#[post("")]
pub async fn upload(
    auth: CliProjectAuth,
    body: web::Json<UploadTrajectoriesRequest>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
    queue: web::Data<Arc<MessageQueue>>,
    spans_stream_publisher: web::Data<Option<Arc<StreamPublisher>>>,
    clickhouse: web::Data<clickhouse::Client>,
) -> ResponseResult {
    let trajectories = body.into_inner().trajectories;
    if trajectories.is_empty() {
        return Ok(
            HttpResponse::BadRequest().json(json!({ "error": "trajectories must not be empty" }))
        );
    }
    let project_id = auth.project_id;
    let clickhouse = clickhouse.get_ref().clone();
    let ingest = IngestContext {
        db: db.into_inner(),
        cache: cache.into_inner(),
        queue: queue.get_ref().clone(),
        spans_stream_publisher: spans_stream_publisher.get_ref().clone(),
    };

    if is_feature_enabled(Feature::UsageLimit) {
        let exceeded = get_workspace_bytes_limit_exceeded(
            ingest.db.clone(),
            clickhouse.clone(),
            ingest.cache.clone(),
            ingest.queue.clone(),
            project_id,
        )
        .await
        .inspect_err(|e| log::error!("Failed to get workspace limits: {e:?}"));
        if exceeded.is_ok_and(|exceeded| exceeded) {
            return Ok(
                HttpResponse::Forbidden().json(json!({ "error": "Workspace data limit exceeded" }))
            );
        }
    }

    // Spawned so a client that disconnects doesn't stop a trace half-published.
    let results = tokio::spawn(async move {
        upload_trajectories(&ingest, &clickhouse, project_id, trajectories).await
    })
    .await
    .map_err(anyhow::Error::from)
    .flatten();
    match results {
        Ok(results) => Ok(HttpResponse::Ok().json(json!({ "trajectories": results }))),
        Err(e) => {
            log::error!("Trajectory upload failed: {e:?}");
            Ok(HttpResponse::InternalServerError()
                .json(json!({ "error": "Trajectory upload failed" })))
        }
    }
}

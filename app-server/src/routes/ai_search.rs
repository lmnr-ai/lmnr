use std::sync::Arc;

use actix_web::{HttpResponse, post, web};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    access_policy::{self, Actor},
    ai_search::{
        self, AiSearch, backfill,
        search::{self, ScoreStats, SearchWindow, TraceMatch},
    },
    cache::Cache,
    db::DB,
    mq::MessageQueue,
    routes::ResponseResult,
};

const DEFAULT_LIMIT: usize = 500;
const DEFAULT_MIN_CONFIDENCE: f64 = 0.5;

const NOT_CONFIGURED: &str =
    "AI search is not configured: set TRAJECTORY_EMBEDDINGS_API_KEY on the app-server";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSearchRequest {
    pub query: String,
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    pub limit: Option<usize>,
    pub min_confidence: Option<f64>,
    #[serde(default)]
    pub include_previews: bool,
    pub actor: Actor,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AiSearchResponse {
    matches: Vec<TraceMatch>,
    stats: ScoreStats,
}

const WORKERS_OFF: &str =
    "Embedding workers are off: set TRAJECTORY_EMBEDDINGS_ENABLED=true on the app-server";

fn not_configured() -> HttpResponse {
    HttpResponse::ServiceUnavailable().json(json!({ "error": NOT_CONFIGURED }))
}

/// Traces that score at least `minConfidence`, best first.
#[post("ai-search")]
pub async fn search_traces(
    project_id: web::Path<Uuid>,
    request: web::Json<AiSearchRequest>,
    ai: web::Data<Option<Arc<AiSearch>>>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> ResponseResult {
    let project_id = project_id.into_inner();
    let request = request.into_inner();
    let Some(ai) = ai.as_ref().as_ref() else {
        return Ok(not_configured());
    };
    let question = request.query.trim();
    if question.is_empty() {
        return Ok(HttpResponse::BadRequest().json(json!({ "error": "query is empty" })));
    }

    // Previews are raw `trajectory_content` text, so under a masking policy
    // they are withheld rather than masked, as with full-text search snippets.
    let policy = access_policy::for_actor_or_masked(
        &request.actor,
        project_id,
        db.into_inner(),
        cache.into_inner(),
    )
    .await;

    let window = SearchWindow {
        start_time: request.start_time,
        end_time: request.end_time,
    };
    let limit = request.limit.unwrap_or(DEFAULT_LIMIT);
    let min_confidence = request.min_confidence.unwrap_or(DEFAULT_MIN_CONFIDENCE);
    let result = search::search(ai, project_id, question, window, limit).await?;

    let mut matches: Vec<TraceMatch> = result
        .matches
        .iter()
        .filter(|m| m.confidence >= min_confidence)
        .cloned()
        .collect();
    if request.include_previews && !policy.mask_pii {
        search::attach_previews(ai, project_id, &mut matches).await?;
    }

    Ok(HttpResponse::Ok().json(AiSearchResponse {
        matches,
        stats: result.stats,
    }))
}

/// Queue the project's traces that have no embedding yet.
#[post("ai-search/backfill")]
pub async fn backfill_embeddings(
    project_id: web::Path<Uuid>,
    ai: web::Data<Option<Arc<AiSearch>>>,
    queue: web::Data<Arc<MessageQueue>>,
) -> ResponseResult {
    let Some(ai) = ai.as_ref().as_ref() else {
        return Ok(not_configured());
    };
    // Search only needs the API key, but the embedding workers also need the
    // flag: without them the queue would fill with rows nobody consumes.
    if !*ai_search::EMBEDDINGS_ENABLED {
        return Ok(HttpResponse::ServiceUnavailable().json(json!({ "error": WORKERS_OFF })));
    }
    let queued = backfill::backfill_project(ai, &queue, project_id.into_inner()).await?;
    Ok(HttpResponse::Ok().json(json!({ "queued": queued })))
}

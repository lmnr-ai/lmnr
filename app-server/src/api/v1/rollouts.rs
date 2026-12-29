use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post, web};
use std::sync::Arc;
use uuid::Uuid;

use super::debugger::{AddBlockRequest, handle_add_block, handle_list_blocks};
use crate::{
    audit,
    auth::Auth,
    cache::Cache,
    db::{
        DB,
        debugger_sessions::{
            create_or_update_debugger_session, delete_debugger_session,
            update_debugger_session_name,
        },
    },
    debugger,
    pubsub::PubSub,
    realtime::{SseMessage, send_to_key},
    routes::types::ResponseResult,
};

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RegisterSessionRequest {
    #[serde(default)]
    pub name: Option<String>,
}

/// Register (idempotent upsert) a debug session. The SDK calls this on the
/// first debug run with the session id it owns; the frontend may also call it
/// to create/rename a session. Incoming traces do NOT implicitly create
/// sessions — registration is explicit.
#[post("rollouts/{session_id}")]
pub async fn register_session(
    req: HttpRequest,
    path: web::Path<Uuid>,
    body: web::Json<RegisterSessionRequest>,
    auth: Auth,
    db: web::Data<DB>,
) -> ResponseResult {
    let db = db.into_inner();
    let session_id = path.into_inner();
    let project_id = auth.project_id;
    let name = body.into_inner().name;

    let session =
        create_or_update_debugger_session(&db.pool, &session_id, &project_id, name).await?;
    audit::target_named(&req, session.id, session.name.clone());

    Ok(HttpResponse::Ok().json(session))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheLookupRequest {
    pub replay_trace_id: Uuid,
    /// Span-id needle (hyphen-stripped suffix match); inclusive boundary.
    pub cache_until: String,
    /// Hex blake3 of the canonicalized non-system input array, computed by the SDK.
    pub input_hash: String,
}

/// Look up a recorded LLM response for a debug replay, warming the server-side
/// cache on the first cold call. The cache identity is
/// `(project_id, replay_trace_id)`; `session_id` stays in the path for routing
/// consistency with the sibling rollout routes but is not part of the cache key.
///
/// Returns one of three outcomes (HTTP 200, discriminated by `outcome`):
/// `hit` (replay this response), `miss` (run live forever), `live` (warmup still
/// running — run live this call, retry next).
#[post("rollouts/{session_id}/cache")]
pub async fn lookup_cache(
    _path: web::Path<Uuid>,
    auth: Auth,
    body: web::Json<CacheLookupRequest>,
    cache: web::Data<Cache>,
    clickhouse: web::Data<clickhouse::Client>,
) -> ResponseResult {
    let project_id = auth.project_id;
    let body = body.into_inner();

    let outcome = debugger::lookup(
        project_id,
        body.replay_trace_id,
        body.cache_until,
        body.input_hash,
        cache.into_inner(),
        clickhouse.as_ref().clone(),
    )
    .await;

    Ok(HttpResponse::Ok().json(outcome))
}

/// `GET /v1/rollouts/{session_id}/blocks` — list a session's blocks, oldest
/// first. Unknown or cross-project session → 404; a registered session with no
/// blocks yet → 200 with an empty list.
#[get("rollouts/{session_id}/blocks")]
pub async fn list_blocks(path: web::Path<Uuid>, auth: Auth, db: web::Data<DB>) -> ResponseResult {
    handle_list_blocks(auth.project_id, path.into_inner(), &db).await
}

/// `POST /v1/rollouts/{session_id}/blocks` — append a block to a session,
/// returning the new block id. Unknown or cross-project session → 404 (the
/// insert is gated on the session existing in the project). Used by the CLI
/// (`debug session add-note`) to attach standalone `text` notes.
#[post("rollouts/{session_id}/blocks")]
pub async fn add_block(
    path: web::Path<Uuid>,
    body: web::Json<AddBlockRequest>,
    auth: Auth,
    db: web::Data<DB>,
    pubsub: web::Data<Arc<PubSub>>,
) -> ResponseResult {
    handle_add_block(
        auth.project_id,
        path.into_inner(),
        body.into_inner(),
        &db,
        pubsub.get_ref().as_ref(),
    )
    .await
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateNameRequest {
    name: String,
}

/// `PATCH /v1/rollouts/{session_id}/name` — rename a debug session. Update-only:
/// unknown session id → 404.
#[patch("rollouts/{session_id}/name")]
pub async fn update_name(
    req: HttpRequest,
    path: web::Path<Uuid>,
    body: web::Json<UpdateNameRequest>,
    auth: Auth,
    db: web::Data<DB>,
    pubsub: web::Data<Arc<PubSub>>,
) -> ResponseResult {
    let db = db.into_inner();
    let session_id = path.into_inner();
    let project_id = auth.project_id;
    let name = body.into_inner().name;

    let updated = update_debugger_session_name(&db.pool, &session_id, &project_id, &name).await?;
    if !updated {
        return Ok(HttpResponse::NotFound().json("Session not found"));
    }
    audit::target_named(&req, session_id, name.clone());

    // Notify the frontend live so an open debugger session view updates its
    // title without a reload. Fire-and-forget (`send_to_key` swallows errors)
    // so a pubsub failure never fails the rename.
    let message = SseMessage {
        event_type: "session_update".to_string(),
        data: serde_json::json!({
            "sessionId": session_id,
            "name": name,
        }),
    };
    let key = format!("rollout_session_{}", session_id);
    send_to_key(pubsub.get_ref().as_ref(), &project_id, &key, message).await;

    Ok(HttpResponse::Ok().finish())
}

#[delete("rollouts/{session_id}")]
pub async fn delete(
    req: HttpRequest,
    path: web::Path<String>,
    auth: Auth,
    db: web::Data<DB>,
    pubsub: web::Data<Arc<PubSub>>,
) -> ResponseResult {
    let db = db.into_inner();
    let session_id =
        Uuid::parse_str(&path.into_inner()).map_err(|_| anyhow::anyhow!("Invalid session ID"))?;
    let project_id = auth.project_id;

    audit::target(&req, [session_id]).await;
    delete_debugger_session(&db.pool, &session_id, &project_id).await?;

    // Send deletion event to frontend via SSE
    let message = SseMessage {
        event_type: "session_deleted".to_string(),
        data: serde_json::json!({
            "session_id": session_id,
        }),
    };
    let key = format!("rollout_session_{}", session_id);
    send_to_key(pubsub.get_ref().as_ref(), &project_id, &key, message).await;

    Ok(HttpResponse::Ok().finish())
}

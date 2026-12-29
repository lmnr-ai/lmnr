//! Signal CRUD (`/v1/signals`), over `signals::service`.

use actix_web::{HttpRequest, HttpResponse, delete, get, patch, post, web};
use serde::Deserialize;
use uuid::Uuid;

use crate::api::v1::routes::is_cli_alias;
use crate::audit;
use crate::auth::Auth;
use crate::cache::Cache;
use crate::db::{self, DB};
use crate::features::{Feature, is_feature_enabled};
use crate::signals::service::{self, SignalInput, UpdateSignalInput};

#[post("/signals")]
pub async fn create_signal(
    req: HttpRequest,
    auth: Auth,
    body: web::Json<SignalInput>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> actix_web::Result<HttpResponse> {
    // A user is subscribed to the signal's alert, like in the UI. A key has no user, so its
    // signal's alert starts with no subscriber.
    let email = match auth.caller.user_id() {
        Some(user_id) => db::users::get_user_email(&db.pool, user_id)
            .await
            .map_err(actix_web::error::ErrorInternalServerError)?,
        None => None,
    };

    let result = service::create_signal(
        db.into_inner(),
        cache.into_inner(),
        auth.project_id,
        email.as_deref(),
        body.into_inner(),
        is_feature_enabled(Feature::Clustering),
    )
    .await;

    if let Ok(signal) = &result {
        audit::target_named(&req, signal.id, signal.name.clone());
    }
    Ok(match result {
        // The alias keeps the status it answered before it shared this handler.
        Ok(signal) if is_cli_alias(&req) => HttpResponse::Ok().json(signal),
        Ok(signal) => HttpResponse::Created().json(signal),
        Err(e) => service::error_response(e),
    })
}

#[derive(Debug, Deserialize)]
pub struct ListSignalsQuery {
    #[serde(default)]
    name: Option<String>,
}

#[get("/signals")]
pub async fn list_signals(
    auth: Auth,
    query: web::Query<ListSignalsQuery>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    let result = service::list_signals(&db.pool, auth.project_id, query.name.as_deref()).await;

    Ok(match result {
        Ok(signals) => HttpResponse::Ok().json(serde_json::json!({ "signals": signals })),
        Err(e) => service::error_response(e),
    })
}

#[get("/signals/{signal_id}")]
pub async fn get_signal(
    auth: Auth,
    path: web::Path<Uuid>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    let result = service::get_signal(&db.pool, auth.project_id, path.into_inner()).await;

    Ok(match result {
        Ok(signal) => HttpResponse::Ok().json(signal),
        Err(e) => service::error_response(e),
    })
}

#[get("/signals/{signal_id}/versions")]
pub async fn list_signal_versions(
    auth: Auth,
    path: web::Path<Uuid>,
    db: web::Data<DB>,
) -> actix_web::Result<HttpResponse> {
    let result = service::list_signal_versions(&db.pool, auth.project_id, path.into_inner()).await;

    Ok(match result {
        Ok(versions) => HttpResponse::Ok().json(serde_json::json!({ "versions": versions })),
        Err(e) => service::error_response(e),
    })
}

#[patch("/signals/{signal_id}")]
pub async fn update_signal(
    req: HttpRequest,
    auth: Auth,
    path: web::Path<Uuid>,
    body: web::Json<UpdateSignalInput>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> actix_web::Result<HttpResponse> {
    let result = service::update_signal(
        &db.pool,
        cache.get_ref(),
        auth.project_id,
        path.into_inner(),
        body.into_inner(),
    )
    .await;

    if let Ok(signal) = &result {
        audit::target_named(&req, signal.id, signal.name.clone());
    }
    Ok(match result {
        Ok(signal) => HttpResponse::Ok().json(signal),
        Err(e) => service::error_response(e),
    })
}

#[delete("/signals/{signal_id}")]
pub async fn delete_signal(
    req: HttpRequest,
    auth: Auth,
    path: web::Path<Uuid>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
    clickhouse: web::Data<clickhouse::Client>,
) -> actix_web::Result<HttpResponse> {
    let signal_id = path.into_inner();
    audit::target(&req, [signal_id]).await;
    let result = service::delete_signal(
        &db.pool,
        cache.get_ref(),
        clickhouse.get_ref(),
        auth.project_id,
        signal_id,
    )
    .await;

    Ok(match result {
        Ok(signal) => HttpResponse::Ok().json(signal),
        Err(e) => service::error_response(e),
    })
}

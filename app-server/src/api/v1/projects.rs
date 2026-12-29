use actix_web::{
    HttpResponse,
    error::{ErrorForbidden, ErrorInternalServerError, ErrorUnauthorized},
    get, post, web,
};
use serde_json::json;

use crate::{
    api::utils::get_api_key_from_raw_value,
    auth::{Auth, CallerAuth, cli_user::is_user_member_of_project},
    cache::Cache,
    db::{self, DB},
};

/// `GET /v1/project`: the project the call acts on, a key's own or the one a user named.
#[get("/project")]
pub async fn get_current_project(auth: Auth) -> actix_web::Result<HttpResponse> {
    Ok(HttpResponse::Ok().json(json!({ "projectId": auth.project_id })))
}

/// `GET /v1/projects`: the user's projects. There is no project to authorize yet, so it takes
/// `CallerAuth`; a key gets a 403.
#[get("/projects")]
pub async fn list_projects(auth: CallerAuth, db: web::Data<DB>) -> actix_web::Result<HttpResponse> {
    let projects = db::projects::get_projects_for_user(&db.pool, &auth.user_id()?)
        .await
        .map_err(ErrorInternalServerError)?;
    Ok(HttpResponse::Ok().json(json!({ "projects": projects })))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveProjectRequest {
    api_key: String,
}

/// `POST /v1/project`: which project a project API key belongs to, for `lmnr-cli setup`.
/// The user token goes in `Authorization` and the key in the body. The user is
/// membership-checked against the resolved project, so a leaked key can't reveal a project
/// they can't access.
#[post("/project")]
pub async fn resolve_project(
    auth: CallerAuth,
    body: web::Json<ResolveProjectRequest>,
    db: web::Data<DB>,
    cache: web::Data<Cache>,
) -> actix_web::Result<HttpResponse> {
    let user_id = auth.user_id()?;
    let cache = cache.into_inner();
    let api_key = get_api_key_from_raw_value(&db.pool, cache.clone(), body.into_inner().api_key)
        .await
        .map_err(|_| ErrorUnauthorized("invalid project API key"))?;

    let is_member = is_user_member_of_project(&db.pool, &cache, user_id, api_key.project_id)
        .await
        .map_err(ErrorInternalServerError)?;
    if !is_member {
        return Err(ErrorForbidden("user is not a member of the project"));
    }

    Ok(HttpResponse::Ok().json(json!({ "projectId": api_key.project_id })))
}

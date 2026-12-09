use crate::auth::{Auth, require};
use actix_web::{HttpResponse, get};
use serde_json::json;

/// `GET /v1/project` — returns the project id behind the supplied project API key
/// (project-key authed). Generic project endpoint, not CLI-specific.
#[get("/project")]
pub async fn get_current_project(
    auth: Auth<require::ProjectsRead>,
) -> actix_web::Result<HttpResponse> {
    Ok(HttpResponse::Ok().json(json!({ "projectId": auth.project_id })))
}

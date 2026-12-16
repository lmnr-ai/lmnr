//! `/api/v1/projects/{project_id}/trace-imports`, called by the Next.js app,
//! which authorizes the project. Failures answer `{ error }` JSON.

use std::sync::Arc;

use actix_web::{HttpRequest, HttpResponse, get, post, web};
use serde::Serialize;
use serde_json::json;
use uuid::Uuid;

use super::{
    service::{self, ImportError, ImportRequest, ImportServices},
    source::SourceError,
};
use crate::{cache::Cache, db::DB, mq::MessageQueue};

/// The app data the handlers read, bundled so each takes one argument.
pub struct ImportData(ImportServices);

impl actix_web::FromRequest for ImportData {
    type Error = actix_web::Error;
    type Future = std::future::Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _: &mut actix_web::dev::Payload) -> Self::Future {
        fn data<T: 'static>(req: &HttpRequest) -> Result<web::Data<T>, actix_web::Error> {
            req.app_data::<web::Data<T>>().cloned().ok_or_else(|| {
                actix_web::error::ErrorInternalServerError("Trace import app data is missing")
            })
        }
        std::future::ready((|| {
            Ok(ImportData(ImportServices {
                db: data::<DB>(req)?.into_inner(),
                cache: data::<Cache>(req)?.into_inner(),
                queue: data::<Arc<MessageQueue>>(req)?.get_ref().clone(),
                clickhouse: data::<clickhouse::Client>(req)?.get_ref().clone(),
            }))
        })())
    }
}

#[post("trace-imports/estimate")]
pub async fn estimate_trace_import(body: web::Json<ImportRequest>) -> HttpResponse {
    respond(service::estimate(body.into_inner()).await)
}

#[post("trace-imports")]
pub async fn create_trace_import(
    path: web::Path<Uuid>,
    data: ImportData,
    body: web::Json<ImportRequest>,
) -> HttpResponse {
    respond(service::create(&data.0, path.into_inner(), body.into_inner()).await)
}

#[get("trace-imports")]
pub async fn list_trace_imports(path: web::Path<Uuid>, data: ImportData) -> HttpResponse {
    respond(
        service::list(&data.0, path.into_inner())
            .await
            .map(|imports| json!({ "traceImports": imports })),
    )
}

#[get("trace-imports/{import_id}")]
pub async fn get_trace_import(path: web::Path<(Uuid, Uuid)>, data: ImportData) -> HttpResponse {
    let (project_id, import_id) = path.into_inner();
    respond(service::get(&data.0, project_id, import_id).await)
}

#[post("trace-imports/{import_id}/cancel")]
pub async fn cancel_trace_import(path: web::Path<(Uuid, Uuid)>, data: ImportData) -> HttpResponse {
    let (project_id, import_id) = path.into_inner();
    respond(service::cancel(&data.0, project_id, import_id).await)
}

fn respond<T: Serialize>(result: Result<T, ImportError>) -> HttpResponse {
    let error = match result {
        Ok(body) => return HttpResponse::Ok().json(body),
        Err(error) => error,
    };
    let message = error.to_string();
    let mut builder = match error {
        // The source's own 401 / 404 is about the request's credentials or
        // config, not about Laminar auth or routes.
        ImportError::BadRequest(_)
        | ImportError::Source(
            SourceError::InvalidRequest(_)
            | SourceError::Unauthorized(_)
            | SourceError::NotFound(_),
        ) => HttpResponse::BadRequest(),
        ImportError::Forbidden(_) => HttpResponse::Forbidden(),
        ImportError::NotFound(_) => HttpResponse::NotFound(),
        ImportError::Source(SourceError::Unavailable(e)) => {
            log::warn!("Trace import source request failed: {e:?}");
            HttpResponse::BadGateway()
        }
        ImportError::Internal(e) => {
            log::error!("Trace import request failed: {e:?}");
            return HttpResponse::InternalServerError()
                .json(json!({ "error": "Trace import request failed" }));
        }
    };
    builder.json(json!({ "error": message }))
}

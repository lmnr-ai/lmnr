//! How `/v1` and `/v1/cli` handlers learn who is calling: [`Auth`] on project routes,
//! [`CallerAuth`] on routes with no project (CLI project discovery).

use actix_web::{
    Error, FromRequest, HttpMessage, HttpRequest,
    dev::Payload,
    error::{ErrorForbidden, ErrorUnauthorized},
};
use futures_util::future::{Either, LocalBoxFuture, Ready, ready};
use uuid::Uuid;

use super::{AuthContext, cli_user, request_verifiers};

/// The caller of a project-scoped route and the project it acts on: a key's own project, or
/// the `x-lmnr-project-id` project a user is a member of.
pub struct Auth {
    pub caller: AuthContext,
    pub project_id: Uuid,
}

/// The caller of a route with no project (CLI project discovery).
pub struct CallerAuth {
    pub caller: AuthContext,
}

fn caller(req: &HttpRequest) -> Result<AuthContext, Error> {
    req.extensions()
        .get::<AuthContext>()
        .cloned()
        // The auth middleware inserts it; absence means the route isn't behind one.
        .ok_or_else(|| ErrorUnauthorized("Not authenticated"))
}

/// The user a token was issued to, for routes that act as one. Keys have none.
fn user_of(caller: &AuthContext) -> Result<Uuid, Error> {
    caller
        .user_id()
        .ok_or_else(|| ErrorForbidden("This route needs a user token"))
}

impl Auth {
    pub fn user_id(&self) -> Result<Uuid, Error> {
        user_of(&self.caller)
    }
}

impl CallerAuth {
    pub fn user_id(&self) -> Result<Uuid, Error> {
        user_of(&self.caller)
    }
}

impl FromRequest for Auth {
    type Error = Error;
    type Future = Either<Ready<Result<Self, Error>>, LocalBoxFuture<'static, Result<Self, Error>>>;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        let caller = match caller(req) {
            Ok(caller) => caller,
            Err(e) => return Either::Left(ready(Err(e))),
        };
        if let Some(project_id) = caller.key_project() {
            return Either::Left(ready(Ok(Self { caller, project_id })));
        }
        let header = req
            .headers()
            .get(cli_user::PROJECT_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let verifiers = request_verifiers(req);
        let req = req.clone();
        Either::Right(Box::pin(async move {
            let project_id = cli_user::cli_project(&req, &caller, header, verifiers).await?;
            Ok(Self { caller, project_id })
        }))
    }
}

impl FromRequest for CallerAuth {
    type Error = Error;
    type Future = Ready<Result<Self, Error>>;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        ready(caller(req).map(|caller| Self { caller }))
    }
}

#[cfg(test)]
mod tests {
    use actix_web::{App, HttpResponse, http::StatusCode, test, web};
    use actix_web_httpauth::middleware::HttpAuthentication;
    use sqlx::postgres::PgPoolOptions;

    use super::*;
    use crate::{
        auth::{context, project_ingestion_validator, project_validator},
        cache::{Cache, CacheTrait, in_memory::InMemoryCache, keys::PROJECT_API_KEY_CACHE_KEY},
        db::DB,
        project_api_keys::hash_api_key,
    };

    const KEY: &str = "default-key";
    const INGEST_ONLY_KEY: &str = "ingest-only-key";

    async fn project(auth: Auth) -> HttpResponse {
        HttpResponse::Ok().body(auth.project_id.to_string())
    }

    async fn call(path: &str, token: Option<&str>) -> (StatusCode, String, Uuid) {
        let project_id = Uuid::new_v4();
        let cache = Cache::InMemory(InMemoryCache::new(None));
        for (raw, is_ingest_only) in [(KEY, false), (INGEST_ONLY_KEY, true)] {
            let key = context::tests::api_key(project_id, is_ingest_only);
            let cache_key = format!("{PROJECT_API_KEY_CACHE_KEY}:{}", hash_api_key(raw));
            cache.insert(&cache_key, key).await.unwrap();
        }
        let db = DB {
            // Never reached: keys come from the cache, and an unknown one fails fast.
            pool: PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(100))
                .connect_lazy("postgres://unused@127.0.0.1:1/unused")
                .unwrap(),
        };
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(db))
                .app_data(web::Data::new(cache))
                .service(
                    web::scope("/v1/traces")
                        .wrap(HttpAuthentication::bearer(project_ingestion_validator))
                        .route("", web::post().to(project)),
                )
                .service(
                    web::scope("/v1")
                        .wrap(HttpAuthentication::bearer(project_validator))
                        .route("/datasets", web::get().to(project)),
                ),
        )
        .await;
        let method = if path == "/v1/traces" {
            actix_web::http::Method::POST
        } else {
            actix_web::http::Method::GET
        };
        let mut req = test::TestRequest::default().method(method).uri(path);
        if let Some(token) = token {
            req = req.insert_header(("Authorization", format!("Bearer {token}")));
        }
        let res = test::call_service(&app, req.to_request()).await;
        let status = res.status();
        let body = String::from_utf8(test::read_body(res).await.to_vec()).unwrap();
        (status, body, project_id)
    }

    #[actix_web::test]
    async fn keys_act_on_their_own_project() {
        let (status, body, project_id) = call("/v1/datasets", Some(KEY)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, project_id.to_string());

        let (status, body, project_id) = call("/v1/traces", Some(INGEST_ONLY_KEY)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, project_id.to_string());
    }

    #[actix_web::test]
    async fn ingest_only_keys_get_a_blank_404_outside_ingestion() {
        let (status, body, _) = call("/v1/datasets", Some(INGEST_ONLY_KEY)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.is_empty());
    }

    #[actix_web::test]
    async fn missing_or_unknown_credentials_are_401() {
        assert_eq!(call("/v1/datasets", None).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(
            call("/v1/datasets", Some("unknown")).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
}

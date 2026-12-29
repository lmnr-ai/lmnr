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
    use std::sync::Arc;

    use actix_web::{App, HttpResponse, http::StatusCode, test, web};
    use actix_web_httpauth::middleware::HttpAuthentication;
    use sqlx::postgres::PgPoolOptions;

    use super::*;
    use crate::{
        auth::{
            cli_user::{
                JwksCache, project_member_cache_key,
                tests::{cache_serving, future_exp, make_key, sign_token},
            },
            context, project_ingestion_validator, project_validator,
        },
        cache::{Cache, CacheTrait, in_memory::InMemoryCache, keys::PROJECT_API_KEY_CACHE_KEY},
        db::DB,
        project_api_keys::hash_api_key,
    };

    const KEY: &str = "default-key";
    const INGEST_ONLY_KEY: &str = "ingest-only-key";

    async fn project(auth: Auth) -> HttpResponse {
        HttpResponse::Ok().body(auth.project_id.to_string())
    }

    /// The user token side of a call: who may see what, and the project header sent.
    #[derive(Default)]
    struct UserCall {
        jwks: Option<JwksCache>,
        /// `(user, project, is_member)`, as the membership cache holds it.
        membership: Option<(Uuid, Uuid, bool)>,
        project_header: Option<String>,
    }

    async fn call(path: &str, token: Option<&str>) -> (StatusCode, String, Uuid) {
        call_as_user(path, token, UserCall::default()).await
    }

    async fn call_as_user(
        path: &str,
        token: Option<&str>,
        user: UserCall,
    ) -> (StatusCode, String, Uuid) {
        let project_id = Uuid::new_v4();
        let cache = Cache::InMemory(InMemoryCache::new(None));
        for (raw, is_ingest_only) in [(KEY, false), (INGEST_ONLY_KEY, true)] {
            let key = context::tests::api_key(project_id, is_ingest_only);
            let cache_key = format!("{PROJECT_API_KEY_CACHE_KEY}:{}", hash_api_key(raw));
            cache.insert(&cache_key, key).await.unwrap();
        }
        if let Some((user_id, project_id, is_member)) = user.membership {
            let cache_key = project_member_cache_key(project_id, user_id);
            cache.insert(&cache_key, is_member).await.unwrap();
        }
        let db = DB {
            // Never reached: keys come from the cache, and an unknown one fails fast.
            pool: PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(100))
                .connect_lazy("postgres://unused@127.0.0.1:1/unused")
                .unwrap(),
        };
        let mut app = App::new();
        if let Some(jwks) = user.jwks {
            app = app.app_data(web::Data::new(Arc::new(jwks)));
        }
        let app = test::init_service(
            app.app_data(web::Data::new(db))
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
        if let Some(project) = user.project_header {
            req = req.insert_header((cli_user::PROJECT_ID_HEADER, project));
        }
        let res = test::call_service(&app, req.to_request()).await;
        let status = res.status();
        let body = String::from_utf8(test::read_body(res).await.to_vec()).unwrap();
        (status, body, project_id)
    }

    #[actix_web::test]
    async fn user_tokens_act_on_the_project_they_name() {
        let (encoding, jwk) = make_key("k1");
        let user_id = Uuid::new_v4();
        let member_project = Uuid::new_v4();
        let token = sign_token(
            &encoding,
            "k1",
            serde_json::json!({ "userId": user_id.to_string(), "exp": future_exp() }),
        );
        let cases = [
            (Some(member_project.to_string()), true, StatusCode::OK),
            (
                Some(member_project.to_string()),
                false,
                StatusCode::FORBIDDEN,
            ),
            (Some("nope".to_string()), true, StatusCode::BAD_REQUEST),
            (None, true, StatusCode::BAD_REQUEST),
        ];
        // Ingestion takes user tokens like every other `/v1` route.
        for path in ["/v1/datasets", "/v1/traces"] {
            for (project_header, is_member, expected) in cases.clone() {
                let (_server, jwks) = cache_serving(vec![jwk.clone()]).await;
                let user = UserCall {
                    jwks: Some(jwks),
                    membership: Some((user_id, member_project, is_member)),
                    project_header,
                };
                let (status, body, _) = call_as_user(path, Some(&token), user).await;
                assert_eq!(status, expected, "{path}");
                if expected == StatusCode::OK {
                    assert_eq!(body, member_project.to_string());
                }
            }
        }
    }

    /// An MCP access token is signed with the same keys, but works on `/v1/mcp` only.
    #[actix_web::test]
    async fn mcp_access_tokens_are_401_outside_mcp() {
        let (encoding, jwk) = make_key("k1");
        let user_id = Uuid::new_v4();
        let project_id = Uuid::new_v4();
        let token = sign_token(
            &encoding,
            "k1",
            serde_json::json!({
                "sub": user_id.to_string(),
                "azp": "client-1",
                "aud": "https://api.example.com/v1/mcp",
                "exp": future_exp(),
            }),
        );
        for path in ["/v1/datasets", "/v1/traces"] {
            let (_server, jwks) = cache_serving(vec![jwk.clone()]).await;
            let user = UserCall {
                jwks: Some(jwks),
                membership: Some((user_id, project_id, true)),
                project_header: Some(project_id.to_string()),
            };
            let (status, _, _) = call_as_user(path, Some(&token), user).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
    }

    #[actix_web::test]
    async fn a_missing_jwks_is_a_server_error_not_a_401() {
        let (encoding, _) = make_key("k1");
        let token = sign_token(&encoding, "k1", serde_json::json!({ "exp": future_exp() }));
        let (status, _, _) = call("/v1/datasets", Some(&token)).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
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

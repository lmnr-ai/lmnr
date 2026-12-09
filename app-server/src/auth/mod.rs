//! Authentication and authorization for the public API. Every credential goes through
//! [`authenticate`], which verifies it into an [`AuthContext`]; the per-surface middlewares
//! below decide which credentials a surface accepts and how a failure is answered. Handlers
//! get the caller from [`Auth`] / [`CallerAuth`], which carry the scope the route needs.

use anyhow::Result;
use sqlx::PgPool;
use std::sync::Arc;

use actix_web::{
    Error, FromRequest, HttpMessage, HttpRequest, HttpResponse,
    body::{EitherBody, MessageBody},
    dev::{ServiceRequest, ServiceResponse},
    middleware::Next,
    web,
};
use actix_web_httpauth::extractors::AuthenticationError;
use actix_web_httpauth::extractors::bearer::{BearerAuth, Config};
use tonic::Status;

use crate::api::utils::get_api_key_from_raw_value;
use crate::cache::Cache;
use crate::db::DB;

pub mod cli_user;
pub mod context;
mod extract;
pub mod mcp_oauth;
#[cfg(test)]
mod route_scopes;
pub mod scope;

pub use context::{AuthContext, AuthorizedProject, Credential, CredentialKind};
pub use extract::{Auth, CallerAuth};
pub use scope::require;

use extract::ScopeCheck;
use scope::Scope;

use cli_user::JwksCache;
use mcp_oauth::McpOAuthConfig;

/// A family of routes, by the credentials it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// `/v1` SDK routes: project API keys, except ingest-only ones.
    Api,
    /// Ingestion over HTTP and gRPC: any project API key.
    Ingest,
    /// `/v1/cli`: CLI user tokens.
    Cli,
    /// `/v1/mcp`: project API keys (except ingest-only ones) and MCP OAuth tokens.
    Mcp,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The credential did not verify, or this surface does not take it.
    #[error("{0}")]
    Invalid(String),
    /// An ingest-only key on MCP.
    #[error("ingest-only project API keys cannot use MCP")]
    IngestOnly,
    /// A verifier this surface needs is not registered: a server misconfiguration.
    #[error("{0} unavailable")]
    Unavailable(&'static str),
}

/// What [`authenticate`] verifies against. The JWKS and the MCP OAuth config are only needed
/// for user tokens.
pub struct Verifiers<'a> {
    pub pool: &'a PgPool,
    pub cache: Arc<Cache>,
    pub jwks: Option<&'a JwksCache>,
    pub mcp_oauth: Option<&'a McpOAuthConfig>,
}

/// Verify `token` as a credential `surface` accepts.
pub async fn authenticate(
    token: &str,
    surface: Surface,
    verifiers: &Verifiers<'_>,
) -> Result<AuthContext, AuthError> {
    let credential = match surface {
        Surface::Api | Surface::Ingest => api_key(token, verifiers).await?,
        Surface::Cli => {
            let jwks = verifiers.jwks.ok_or(AuthError::Unavailable("JWKS"))?;
            let user_id = cli_user::verify_jwt(token, jwks)
                .await
                .map_err(|e| AuthError::Invalid(format!("invalid CLI token: {e}")))?;
            Credential::CliToken { user_id }
        }
        Surface::Mcp if mcp_oauth::is_jwt(token) => {
            let config = verifiers.mcp_oauth.ok_or_else(|| {
                AuthError::Invalid("OAuth is not enabled on this server".to_string())
            })?;
            let jwks = verifiers.jwks.ok_or(AuthError::Unavailable("JWKS"))?;
            let user = mcp_oauth::verify_access_token(token, jwks, config)
                .await
                .map_err(|e| AuthError::Invalid(format!("invalid access token: {e}")))?;
            Credential::McpOAuth(user)
        }
        Surface::Mcp => api_key(token, verifiers).await?,
    };
    // MCP refuses ingest-only keys at the door: its scopes are per tool call, after
    // `initialize`. `/v1` lets them through to the route's scope check.
    if let Credential::ApiKey(key) = &credential
        && key.is_ingest_only
        && surface == Surface::Mcp
    {
        return Err(AuthError::IngestOnly);
    }
    Ok(AuthContext::new(credential, surface))
}

async fn api_key(token: &str, verifiers: &Verifiers<'_>) -> Result<Credential, AuthError> {
    get_api_key_from_raw_value(verifiers.pool, verifiers.cache.clone(), token.to_string())
        .await
        .map(Credential::ApiKey)
        .map_err(|e| AuthError::Invalid(format!("invalid project API key: {e}")))
}

/// The verifiers registered in app data. `None` when the database or cache is missing.
pub(crate) fn request_verifiers(req: &HttpRequest) -> Option<(Arc<DB>, Arc<Cache>)> {
    let db = req.app_data::<web::Data<DB>>()?.clone().into_inner();
    let cache = req.app_data::<web::Data<Cache>>()?.clone().into_inner();
    Some((db, cache))
}

/// Auth middleware of the `/v1` SDK routes (`Surface::Api`).
pub async fn api_auth<B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    route_auth(req, next, Surface::Api).await
}

/// Auth middleware of the HTTP ingestion routes (`Surface::Ingest`).
pub async fn ingest_auth<B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    route_auth(req, next, Surface::Ingest).await
}

/// Auth middleware of the whole `/v1/cli` scope (`Surface::Cli`). Identity only: the project
/// comes from each handler's [`Auth`] extractor.
pub async fn cli_auth<B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    route_auth(req, next, Surface::Cli).await
}

/// Verifies the bearer credential into an [`AuthContext`], then answers a request its route's
/// scope check (or, for a route that declares none, the surface rule) denied. Failures are
/// responses, not errors, as with `actix_web_httpauth`, so outer middlewares still see them.
async fn route_auth<B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
    surface: Surface,
) -> Result<ServiceResponse<EitherBody<B>>, Error> {
    let credentials = match BearerAuth::extract(req.request()).await {
        Ok(credentials) => credentials,
        Err(e) => return Ok(req.error_response(e).map_into_right_body()),
    };
    let caller = match verify_route_credential(&req, credentials.token(), surface).await {
        Ok(caller) => caller,
        Err(e) => return Ok(req.error_response(e).map_into_right_body()),
    };
    req.extensions_mut().insert(caller);
    let res = next.call(req).await?;

    let check = res.request().extensions().get::<ScopeCheck>().copied();
    let allowed = match check {
        Some(check) => check.allowed,
        None => {
            let request = res.request();
            if let Some(route) = request.match_pattern() {
                log::error!(
                    "{} {route} declares no scope; take auth::Auth in its handler",
                    request.method()
                );
            }
            let caller = request.extensions().get::<AuthContext>().cloned();
            caller.is_none_or(|caller| caller.surface_allows())
        }
    };
    if allowed {
        return Ok(res.map_into_left_body());
    }
    let (request, _) = res.into_parts();
    // Unattributed, as when the middleware rejected the key outright: audit and usage skip it.
    let caller = request.extensions_mut().remove::<AuthContext>();
    if let Some(project_id) = caller.and_then(|caller| caller.key_project()) {
        log::warn!(
            "Ingest-only API key attempted to access restricted endpoint: project_id={project_id}"
        );
    }
    let response = HttpResponse::NotFound().finish();
    Ok(ServiceResponse::new(request, response).map_into_right_body())
}

async fn verify_route_credential(
    req: &ServiceRequest,
    token: &str,
    surface: Surface,
) -> Result<AuthContext, Error> {
    // A missing verifier is a server misconfiguration, not a client auth failure: a 401 would
    // send the CLI into a re-login loop against a server that can never verify tokens.
    let unavailable = || {
        let message = match surface {
            Surface::Cli => "CLI auth unavailable",
            _ => "auth unavailable",
        };
        actix_web::error::ErrorInternalServerError(message)
    };
    let Some((db, cache)) = request_verifiers(req.request()) else {
        log::error!(
            "DB or cache not registered in app_data; {surface:?} credentials cannot be verified"
        );
        return Err(unavailable());
    };
    let jwks = req.app_data::<web::Data<Arc<JwksCache>>>();
    let verifiers = Verifiers {
        pool: &db.pool,
        cache,
        jwks: jwks.map(|jwks| jwks.as_ref().as_ref()),
        mcp_oauth: None,
    };
    authenticate(token, surface, &verifiers)
        .await
        .map_err(|e| match e {
            AuthError::Unavailable(what) => {
                log::error!(
                    "{what} not registered in app_data; {surface:?} credentials cannot be verified"
                );
                unavailable()
            }
            e => {
                match surface {
                    Surface::Cli => log::warn!("CLI user JWT verification failed: {e}"),
                    _ => log::error!("Error validating project_token: {e}"),
                }
                let config = req.app_data::<Config>().cloned().unwrap_or_default();
                AuthenticationError::from(config).into()
            }
        })
}

/// Authenticates gRPC trace and log ingestion (`service` names it in logs), which needs
/// `traces:ingest`.
pub async fn authenticate_request(
    metadata: &tonic::metadata::MetadataMap,
    pool: &PgPool,
    cache: Arc<Cache>,
    service: &str,
) -> anyhow::Result<AuthContext> {
    let token = extract_bearer_token(metadata)?;
    let verifiers = Verifiers {
        pool,
        cache,
        jwks: None,
        mcp_oauth: None,
    };
    let caller = authenticate(&token, Surface::Ingest, &verifiers).await?;
    if !caller.authorize(Scope::TracesIngest, || format!("gRPC {service} export")) {
        anyhow::bail!("credential may not use gRPC {service} export");
    }
    Ok(caller)
}

fn extract_bearer_token(metadata: &tonic::metadata::MetadataMap) -> anyhow::Result<String> {
    // Default OpenTelemetry gRPC exporter uses `"authorization"` with lowercase `a`,
    // but users may use `"Authorization"` with uppercase `A` in custom exporters.
    let header = metadata
        .get("authorization")
        .or(metadata.get("Authorization"));
    if let Some(auth_header) = header {
        let auth_str = auth_header
            .to_str()
            .map_err(|_| Status::unauthenticated("Invalid token"))?;
        if auth_str.starts_with("Bearer ") {
            return Ok(auth_str.trim_start_matches("Bearer ").to_string());
        }
    }
    Err(anyhow::anyhow!("No bearer token found"))
}

#[cfg(test)]
mod tests {
    use actix_web::{
        App, HttpResponse,
        body::MessageBody,
        dev::{ServiceRequest, ServiceResponse},
        http::StatusCode,
        middleware::{Next, from_fn},
        test, web,
    };
    use sqlx::postgres::PgPoolOptions;
    use uuid::Uuid;

    use super::*;
    use crate::{
        cache::{CacheTrait, in_memory::InMemoryCache, keys::PROJECT_API_KEY_CACHE_KEY},
        project_api_keys::hash_api_key,
    };

    const KEY: &str = "default-key";
    const INGEST_ONLY_KEY: &str = "ingest-only-key";

    /// Per request, so tests running in parallel can't see each other's handlers.
    #[derive(Clone, Copy)]
    struct HandlerRan;

    async fn datasets(req: HttpRequest, _auth: Auth<require::DatasetsRead>) -> HttpResponse {
        req.extensions_mut().insert(HandlerRan);
        HttpResponse::Ok().finish()
    }

    async fn traces(_auth: Auth<require::TracesIngest>) -> HttpResponse {
        HttpResponse::Ok().finish()
    }

    async fn unscoped() -> HttpResponse {
        HttpResponse::Ok().finish()
    }

    /// Stands in for the audit and usage middlewares, which run outside auth.
    async fn caller_header(
        req: ServiceRequest,
        next: Next<impl MessageBody>,
    ) -> Result<ServiceResponse<impl MessageBody>, Error> {
        let mut res = next.call(req).await?;
        let extensions = res.request().extensions();
        let seen = extensions.get::<AuthContext>().is_some();
        let ran = extensions.get::<HandlerRan>().is_some();
        drop(extensions);
        res.headers_mut().insert(
            actix_web::http::header::HeaderName::from_static("x-caller-seen"),
            actix_web::http::header::HeaderValue::from_static(if seen { "1" } else { "0" }),
        );
        res.headers_mut().insert(
            actix_web::http::header::HeaderName::from_static("x-handler-ran"),
            actix_web::http::header::HeaderValue::from_static(if ran { "1" } else { "0" }),
        );
        Ok(res)
    }

    async fn cache_with_keys() -> Cache {
        let cache = Cache::InMemory(InMemoryCache::new(None));
        for (raw, is_ingest_only) in [(KEY, false), (INGEST_ONLY_KEY, true)] {
            let key = context::tests::api_key(Uuid::new_v4(), is_ingest_only);
            let cache_key = format!("{PROJECT_API_KEY_CACHE_KEY}:{}", hash_api_key(raw));
            cache.insert(&cache_key, key).await.unwrap();
        }
        cache
    }

    async fn call(path: &str, token: Option<&str>) -> ServiceResponse {
        let db = DB {
            // Never reached: keys come from the cache, and an unknown one fails fast.
            pool: PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(100))
                .connect_lazy("postgres://unused@127.0.0.1:1/unused")
                .unwrap(),
        };
        let app = test::init_service(
            App::new()
                .wrap(from_fn(caller_header))
                .app_data(web::Data::new(db))
                .app_data(web::Data::new(cache_with_keys().await))
                .service(
                    web::scope("/v1/traces")
                        .wrap(from_fn(ingest_auth))
                        .route("", web::post().to(traces)),
                )
                .service(
                    web::scope("/v1")
                        .wrap(from_fn(api_auth))
                        .route("/datasets", web::get().to(datasets))
                        .route("/unscoped", web::get().to(unscoped)),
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
        test::call_service(&app, req.to_request())
            .await
            .map_into_boxed_body()
    }

    fn caller_seen(res: &ServiceResponse) -> bool {
        res.headers().get("x-caller-seen").unwrap() == "1"
    }

    #[actix_web::test]
    async fn keys_reach_routes_their_scopes_cover() {
        let res = call("/v1/datasets", Some(KEY)).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(caller_seen(&res));
        assert_eq!(res.headers().get("x-handler-ran").unwrap(), "1");

        let res = call("/v1/traces", Some(INGEST_ONLY_KEY)).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(caller_seen(&res));
    }

    /// The answer an ingest-only key got from the middleware before scopes: a blank 404,
    /// the handler never runs, and nothing outside auth sees a caller to audit.
    #[actix_web::test]
    async fn ingest_only_keys_get_a_blank_404_outside_ingestion() {
        let res = call("/v1/datasets", Some(INGEST_ONLY_KEY)).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert!(!caller_seen(&res));
        assert_eq!(res.headers().get("x-handler-ran").unwrap(), "0");
        let body = test::read_body(res).await;
        assert!(body.is_empty());

        // A route without a scope falls back to the surface rule.
        let res = call("/v1/unscoped", Some(INGEST_ONLY_KEY)).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert!(!caller_seen(&res));
    }

    #[actix_web::test]
    async fn missing_or_unknown_credentials_are_401() {
        assert_eq!(
            call("/v1/datasets", None).await.status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            call("/v1/datasets", Some("unknown")).await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
}

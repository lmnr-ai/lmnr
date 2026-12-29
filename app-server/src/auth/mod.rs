//! Authentication for the public API. Every credential goes through [`authenticate`], which
//! verifies it into an [`AuthContext`]; the per-surface middlewares below only decide which
//! credentials a surface accepts and how a failure is answered. Handlers get the caller from
//! [`Auth`] / [`CallerAuth`].

use sqlx::PgPool;
use std::sync::Arc;

use actix_web::Error;
use actix_web::dev::ServiceRequest;
use actix_web::web;
use actix_web::{HttpMessage, HttpRequest};
use actix_web_httpauth::extractors::AuthenticationError;
use actix_web_httpauth::extractors::bearer::{BearerAuth, Config};
use uuid::Uuid;

use crate::api::utils::get_api_key_from_raw_value;
use crate::cache::Cache;
use crate::db::DB;

pub mod cli_user;
pub mod context;
mod extract;
pub mod grpc;
pub mod mcp_oauth;

pub use context::{AuthContext, AuthorizedProject, Credential, CredentialKind};
pub use extract::{Auth, CallerAuth};

use cli_user::JwksCache;
use mcp_oauth::McpOAuthConfig;

/// A family of routes, by the credentials it accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// `/v1`: project API keys (except ingest-only ones) and CLI user tokens.
    Api,
    /// Ingestion: any project API key, and over HTTP also CLI user tokens. gRPC registers no
    /// JWKS, so it takes keys alone.
    Ingest,
    /// `/v1/cli`: CLI user tokens.
    Cli,
    /// `/v1/mcp`: project API keys (except ingest-only ones) and MCP OAuth tokens, which no
    /// other surface takes.
    Mcp,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The credential did not verify, or this surface does not take it.
    #[error("{0}")]
    Invalid(String),
    /// An ingest-only key outside ingestion.
    #[error("ingest-only project API keys cannot use this endpoint")]
    IngestOnly { project_id: Uuid },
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
        Surface::Api | Surface::Ingest if mcp_oauth::is_jwt(token) => {
            cli_token(token, verifiers).await?
        }
        Surface::Api | Surface::Ingest => api_key(token, verifiers).await?,
        Surface::Cli => cli_token(token, verifiers).await?,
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
    if let Credential::ApiKey(key) = &credential
        && key.is_ingest_only
        && surface != Surface::Ingest
    {
        return Err(AuthError::IngestOnly {
            project_id: key.project_id,
        });
    }
    Ok(AuthContext::new(credential))
}

async fn cli_token(token: &str, verifiers: &Verifiers<'_>) -> Result<Credential, AuthError> {
    let jwks = verifiers.jwks.ok_or(AuthError::Unavailable("JWKS"))?;
    let user_id = cli_user::verify_jwt(token, jwks)
        .await
        .map_err(|e| AuthError::Invalid(format!("invalid CLI token: {e}")))?;
    Ok(Credential::CliToken { user_id })
}

async fn api_key(token: &str, verifiers: &Verifiers<'_>) -> Result<Credential, AuthError> {
    get_api_key_from_raw_value(verifiers.pool, verifiers.cache.clone(), token.to_string())
        .await
        .map(Credential::ApiKey)
        // Sentry drops messages saying "invalid project API key", so don't add it to a database error.
        .map_err(|e| AuthError::Invalid(e.to_string()))
}

/// The verifiers registered in app data. `None` when the database or cache is missing.
pub(crate) fn request_verifiers(req: &HttpRequest) -> Option<(Arc<DB>, Arc<Cache>)> {
    let db = req.app_data::<web::Data<DB>>()?.clone().into_inner();
    let cache = req.app_data::<web::Data<Cache>>()?.clone().into_inner();
    Some((db, cache))
}

async fn validate_credential(
    req: ServiceRequest,
    credentials: BearerAuth,
    surface: Surface,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    let config = req
        .app_data::<Config>()
        .map(|data| data.clone())
        .unwrap_or_else(Default::default);

    let Some((db, cache)) = request_verifiers(req.request()) else {
        log::error!("DB or cache not registered in app_data; credentials cannot be verified");
        return Err((
            actix_web::error::ErrorInternalServerError("auth unavailable"),
            req,
        ));
    };
    let jwks = req.app_data::<web::Data<Arc<JwksCache>>>().cloned();
    let verifiers = Verifiers {
        pool: &db.pool,
        cache,
        jwks: jwks.as_ref().map(|jwks| jwks.get_ref().as_ref()),
        mcp_oauth: None,
    };

    match authenticate(credentials.token(), surface, &verifiers).await {
        Ok(context) => {
            req.extensions_mut().insert(context);
            Ok(req)
        }
        Err(AuthError::IngestOnly { project_id }) => {
            log::warn!(
                "Ingest-only API key attempted to access restricted endpoint: project_id={project_id}"
            );
            // Return a blank 404 to match default actix web behavior
            let response = actix_web::HttpResponse::NotFound().finish();
            Err((
                actix_web::error::InternalError::from_response("", response).into(),
                req,
            ))
        }
        // Not a 401: that would send the caller to log in again against a server that can't
        // verify its token.
        Err(AuthError::Unavailable(what)) => {
            log::error!("{what} unavailable; user tokens cannot be verified");
            Err((
                actix_web::error::ErrorInternalServerError("auth unavailable"),
                req,
            ))
        }
        Err(e) => {
            // User tokens expire every 15 minutes, so a stale one is no error of ours.
            if mcp_oauth::is_jwt(credentials.token()) {
                log::warn!("User token verification failed: {e}");
            } else {
                log::error!("Error validating project_token: {}", e);
            }
            Err((AuthenticationError::from(config).into(), req))
        }
    }
}

/// `/v1` validator: project API keys except ingest-only ones, and CLI user tokens
pub async fn project_validator(
    req: ServiceRequest,
    credentials: BearerAuth,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    validate_credential(req, credentials, Surface::Api).await
}

/// Ingestion validator: any project API key, ingest-only ones included, and CLI user tokens
pub async fn project_ingestion_validator(
    req: ServiceRequest,
    credentials: BearerAuth,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    validate_credential(req, credentials, Surface::Ingest).await
}

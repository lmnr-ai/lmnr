//! Authentication for the public API. Every credential goes through [`authenticate`], which
//! verifies it into an [`AuthContext`]; the per-surface middlewares below only decide which
//! credentials a surface accepts and how a failure is answered.

use anyhow::Result;
use sqlx::PgPool;
use std::future::{Ready, ready};
use std::sync::Arc;

use actix_web::Error;
use actix_web::dev::Payload;
use actix_web::dev::ServiceRequest;
use actix_web::web;
use actix_web::{FromRequest, HttpMessage, HttpRequest};
use actix_web_httpauth::extractors::AuthenticationError;
use actix_web_httpauth::extractors::bearer::{BearerAuth, Config};
use tonic::Status;
use uuid::Uuid;

use crate::api::utils::get_api_key_from_raw_value;
use crate::cache::Cache;
use crate::db::DB;
use crate::db::project_api_keys::ProjectApiKey;

pub mod cli_user;
pub mod context;
pub mod mcp_oauth;

pub use context::{AuthContext, AuthorizedProject, Credential, CredentialKind};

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

impl FromRequest for ProjectApiKey {
    type Error = Error;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        match req
            .extensions()
            .get::<AuthContext>()
            .map(AuthContext::credential)
        {
            Some(Credential::ApiKey(key)) => ready(Ok(key.clone())),
            _ => ready(Err(actix_web::error::ParseError::Incomplete.into())),
        }
    }
}

async fn validate_project_api_key(
    req: ServiceRequest,
    credentials: BearerAuth,
    surface: Surface,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    let config = req
        .app_data::<Config>()
        .map(|data| data.clone())
        .unwrap_or_else(Default::default);

    let Some((db, cache)) = request_verifiers(req.request()) else {
        log::error!("DB or cache not registered in app_data; project API keys cannot be verified");
        return Err((
            actix_web::error::ErrorInternalServerError("auth unavailable"),
            req,
        ));
    };
    let verifiers = Verifiers {
        pool: &db.pool,
        cache,
        jwks: None,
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
        Err(e) => {
            log::error!("Error validating project_token: {}", e);
            Err((AuthenticationError::from(config).into(), req))
        }
    }
}

/// Standard project validator - blocks ingest-only keys
pub async fn project_validator(
    req: ServiceRequest,
    credentials: BearerAuth,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    validate_project_api_key(req, credentials, Surface::Api).await
}

/// Ingestion validator - allows ingest-only keys for trace ingestion endpoints
pub async fn project_ingestion_validator(
    req: ServiceRequest,
    credentials: BearerAuth,
) -> Result<ServiceRequest, (Error, ServiceRequest)> {
    validate_project_api_key(req, credentials, Surface::Ingest).await
}

/// Authenticates gRPC trace and log ingestion, which accepts ingest-only keys.
pub async fn authenticate_request(
    metadata: &tonic::metadata::MetadataMap,
    pool: &PgPool,
    cache: Arc<Cache>,
) -> anyhow::Result<AuthContext> {
    let token = extract_bearer_token(metadata)?;
    let verifiers = Verifiers {
        pool,
        cache,
        jwks: None,
        mcp_oauth: None,
    };
    Ok(authenticate(&token, Surface::Ingest, &verifiers).await?)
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

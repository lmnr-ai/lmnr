//! Project API key auth for the gRPC ingestion services.
//!
//! Generated tonic servers decode a message before they call its handler. [`RequireProjectKey`]
//! wraps the whole service instead, so the key is checked from the headers alone.

use std::{
    convert::Infallible,
    sync::Arc,
    task::{Context, Poll},
};

use sqlx::PgPool;
use tonic::{
    Extensions, Status,
    body::Body,
    codegen::{
        BoxFuture, Service,
        http::{HeaderMap, Request, Response, header::AUTHORIZATION},
    },
    server::NamedService,
};

use super::{AuthContext, Credential, Surface, Verifiers};
use crate::{
    cache::Cache,
    db::{DB, project_api_keys::ProjectApiKey},
};

/// Accepts default and ingest-only keys, as these services only write to the project.
/// Handlers read the key back with [`project_api_key`].
#[derive(Clone)]
pub struct RequireProjectKey<S> {
    inner: S,
    db: Arc<DB>,
    cache: Arc<Cache>,
}

impl<S> RequireProjectKey<S> {
    pub fn new(inner: S, db: Arc<DB>, cache: Arc<Cache>) -> Self {
        Self { inner, db, cache }
    }
}

impl<S: NamedService> NamedService for RequireProjectKey<S> {
    const NAME: &'static str = S::NAME;
}

impl<S> Service<Request<Body>> for RequireProjectKey<S>
where
    S: Service<Request<Body>, Response = Response<Body>, Error = Infallible>
        + Clone
        + Send
        + 'static,
    S::Future: Send + 'static,
{
    type Response = Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: Request<Body>) -> Self::Future {
        // The clone may not be ready, so call the instance `poll_ready` checked.
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let (db, cache) = (self.db.clone(), self.cache.clone());
        Box::pin(async move {
            match authenticate(request.headers(), &db.pool, cache).await {
                Ok(context) => {
                    request.extensions_mut().insert(context);
                    inner.call(request).await
                }
                Err(_) => {
                    Ok(Status::unauthenticated("Failed to authenticate request").into_http())
                }
            }
        })
    }
}

/// The key [`RequireProjectKey`] verified for this request.
pub fn project_api_key(extensions: &Extensions) -> Result<&ProjectApiKey, Status> {
    match extensions.get::<AuthContext>().map(AuthContext::credential) {
        Some(Credential::ApiKey(key)) => Ok(key),
        _ => Err(Status::unauthenticated("Failed to authenticate request")),
    }
}

async fn authenticate(
    headers: &HeaderMap,
    pool: &PgPool,
    cache: Arc<Cache>,
) -> anyhow::Result<AuthContext> {
    let token = bearer_token(headers).ok_or_else(|| anyhow::anyhow!("No bearer token found"))?;
    let verifiers = Verifiers {
        pool,
        cache,
        jwks: None,
        mcp_oauth: None,
    };
    Ok(super::authenticate(token, Surface::Ingest, &verifiers).await?)
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use tonic::Code;

    use super::*;
    use crate::cache::in_memory::InMemoryCache;

    /// Stands in for a generated server; records whether a request got through.
    #[derive(Clone)]
    struct Inner(Arc<AtomicBool>);

    impl Service<Request<Body>> for Inner {
        type Response = Response<Body>;
        type Error = Infallible;
        type Future = BoxFuture<Self::Response, Self::Error>;

        fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn call(&mut self, _: Request<Body>) -> Self::Future {
            self.0.store(true, Ordering::SeqCst);
            Box::pin(async { Ok(Response::new(Body::default())) })
        }
    }

    #[tokio::test]
    async fn requests_without_a_key_never_reach_the_service() {
        let reached = Arc::new(AtomicBool::new(false));
        let pool = PgPool::connect_lazy("postgres://localhost/unused").unwrap();
        let mut service = RequireProjectKey::new(
            Inner(reached.clone()),
            Arc::new(DB { pool }),
            Arc::new(Cache::InMemory(InMemoryCache::new(None))),
        );
        for authorization in [None, Some("Basic abc")] {
            let mut request = Request::new(Body::default());
            if let Some(value) = authorization {
                request
                    .headers_mut()
                    .insert(AUTHORIZATION, value.parse().unwrap());
            }
            let response = service.call(request).await.unwrap();
            let status = Status::from_header_map(response.headers()).unwrap();
            assert_eq!(status.code(), Code::Unauthenticated);
        }
        assert!(!reached.load(Ordering::SeqCst));
    }
}

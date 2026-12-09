//! How `/v1` and `/v1/cli` handlers learn who is calling. The only extractors are [`Auth`] and
//! [`CallerAuth`], and both name the scope the route needs as a type parameter, so a route
//! cannot be written without one. `route_scopes.rs` lists every route with its scope.

use std::marker::PhantomData;

use actix_web::{
    Error, FromRequest, HttpMessage, HttpRequest, HttpResponse,
    dev::Payload,
    error::{ErrorForbidden, ErrorUnauthorized, InternalError},
};
use futures_util::future::{Either, LocalBoxFuture, Ready, ready};
use uuid::Uuid;

use super::{AuthContext, cli_user, request_verifiers, scope::RequiredScope};

/// The caller of a project-scoped route, authorized for scope `S` and for `project_id`: a key's
/// own project, or the `x-lmnr-project-id` project a user is a member of.
pub struct Auth<S: RequiredScope> {
    pub caller: AuthContext,
    pub project_id: Uuid,
    scope: PhantomData<S>,
}

/// The caller of a route with no project (CLI project discovery), authorized for scope `S`.
pub struct CallerAuth<S: RequiredScope> {
    pub caller: AuthContext,
    scope: PhantomData<S>,
}

/// The scope decision of the request's route, read back by the auth middleware
/// (`auth::route_auth`), which answers a denied request.
#[derive(Clone, Copy)]
pub(super) struct ScopeCheck {
    pub allowed: bool,
}

/// Decided synchronously in `from_request`, which actix calls for every argument before
/// polling any, so the decision is recorded even when another extractor fails first.
fn check_scope<S: RequiredScope>(req: &HttpRequest) -> Result<AuthContext, Error> {
    let caller = req
        .extensions()
        .get::<AuthContext>()
        .cloned()
        // The auth middleware inserts it; absence means the route isn't behind one.
        .ok_or_else(|| ErrorUnauthorized("Not authenticated"))?;
    let allowed = caller.authorize(S::SCOPE, || {
        let route = req
            .match_pattern()
            .unwrap_or_else(|| req.path().to_string());
        format!("{} {route}", req.method())
    });
    req.extensions_mut().insert(ScopeCheck { allowed });
    if allowed {
        Ok(caller)
    } else {
        Err(not_found())
    }
}

/// The user a token was issued to, for routes that act as one. Keys have none.
fn user_of(caller: &AuthContext) -> Result<Uuid, Error> {
    caller
        .user_id()
        .ok_or_else(|| ErrorForbidden("This route needs a user token"))
}

impl<S: RequiredScope> Auth<S> {
    pub fn user_id(&self) -> Result<Uuid, Error> {
        user_of(&self.caller)
    }
}

impl<S: RequiredScope> CallerAuth<S> {
    pub fn user_id(&self) -> Result<Uuid, Error> {
        user_of(&self.caller)
    }
}

/// A blank 404, as actix answers an unknown route: a denied caller learns nothing.
fn not_found() -> Error {
    InternalError::from_response("", HttpResponse::NotFound().finish()).into()
}

impl<S: RequiredScope> FromRequest for Auth<S> {
    type Error = Error;
    type Future = Either<Ready<Result<Self, Error>>, LocalBoxFuture<'static, Result<Self, Error>>>;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        let caller = match check_scope::<S>(req) {
            Ok(caller) => caller,
            Err(e) => return Either::Left(ready(Err(e))),
        };
        if let Some(project_id) = caller.key_project() {
            return Either::Left(ready(Ok(Self {
                caller,
                project_id,
                scope: PhantomData,
            })));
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
            Ok(Self {
                caller,
                project_id,
                scope: PhantomData,
            })
        }))
    }
}

impl<S: RequiredScope> FromRequest for CallerAuth<S> {
    type Error = Error;
    type Future = Ready<Result<Self, Error>>;

    fn from_request(req: &HttpRequest, _payload: &mut Payload) -> Self::Future {
        ready(check_scope::<S>(req).map(|caller| Self {
            caller,
            scope: PhantomData,
        }))
    }
}

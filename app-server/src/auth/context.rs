//! Who is calling the public API. Every credential the API accepts (project API keys, CLI user
//! tokens, MCP OAuth tokens) verifies into one [`AuthContext`], which decides who the caller is,
//! which project a call may act on, and how the caller is recorded in the audit log.

use std::{fmt::Display, sync::LazyLock};

use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Surface,
    cli_user::is_user_member_of_project,
    mcp_oauth::McpUser,
    scope::{Scope, Scopes},
};
use crate::{
    access_policy::Actor,
    audit::AuditActor,
    cache::Cache,
    db::{DB, project_api_keys::ProjectApiKey},
    env,
    posthog::UsageActor,
};

/// Read once: [`AuthContext::authorize`] runs on every request, ingestion included.
static SCOPES_ENFORCED: LazyLock<bool> = LazyLock::new(|| env::auth::SCOPES_ENFORCED.get());

/// A verified credential.
#[derive(Clone, Debug)]
pub enum Credential {
    /// A project API key, bound to its project.
    ApiKey(ProjectApiKey),
    /// A CLI user token (the frontend's `/api/auth/token` JWT).
    CliToken { user_id: Uuid },
    /// An MCP OAuth access token.
    McpOAuth(McpUser),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialKind {
    ApiKey,
    CliToken,
    McpOAuth,
}

impl CredentialKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApiKey => "api_key",
            Self::CliToken => "cli_token",
            Self::McpOAuth => "mcp_oauth",
        }
    }
}

/// The verified caller of a `/v1`, `/v1/cli`, `/v1/mcp` or gRPC ingestion request. The auth
/// middleware inserts it into request extensions.
#[derive(Clone, Debug)]
pub struct AuthContext {
    credential: Credential,
    surface: Surface,
}

/// The project a user's call was authorized for, inserted into request extensions once the
/// membership check passed. A key's project needs none: it is [`AuthContext::key_project`].
#[derive(Clone, Copy, Debug)]
pub struct AuthorizedProject(pub Uuid);

/// Why a caller may not act on a project.
#[derive(Debug)]
pub enum ProjectAccessError {
    /// A user named no project.
    Missing,
    /// A key asked for a project other than its own.
    OtherProject { key_project: Uuid, requested: Uuid },
    /// The user is not a member of the project, or it does not exist.
    NotMember(Uuid),
    /// The membership check itself failed.
    Internal(anyhow::Error),
}

impl AuthContext {
    pub fn new(credential: Credential, surface: Surface) -> Self {
        Self {
            credential,
            surface,
        }
    }

    /// Ingest-only keys hold `traces:ingest` alone; every other credential holds every scope.
    pub fn scopes(&self) -> Scopes {
        match &self.credential {
            Credential::ApiKey(key) if key.is_ingest_only => Scopes::of(&[Scope::TracesIngest]),
            _ => Scopes::all(),
        }
    }

    /// The rule scopes replace: an ingest-only key may use ingestion and nothing else.
    pub(crate) fn surface_allows(&self) -> bool {
        match &self.credential {
            Credential::ApiKey(key) => !key.is_ingest_only || self.surface == Surface::Ingest,
            Credential::CliToken { .. } | Credential::McpOAuth(_) => true,
        }
    }

    /// Whether the caller may use `target` (a route pattern or MCP tool), which needs `scope`.
    /// Until `AUTH_SCOPES_ENFORCED` is on the surface rule decides, and any call where the
    /// scope check disagrees with it is logged.
    /// `target` is only built for the log, off the hot path.
    pub fn authorize<T: Display>(&self, scope: Scope, target: impl FnOnce() -> T) -> bool {
        let by_scope = self.scopes().contains(scope);
        let by_surface = self.surface_allows();
        if by_scope != by_surface {
            log::warn!(
                "auth scope disagreement on {}: needs {}, {} credential {} on {:?} is {} by scope and {} by surface (decided by {})",
                target(),
                scope.as_str(),
                self.kind().as_str(),
                self.credential_id().unwrap_or_default(),
                self.surface,
                verdict(by_scope),
                verdict(by_surface),
                if *SCOPES_ENFORCED { "scope" } else { "surface" },
            );
        }
        if *SCOPES_ENFORCED {
            by_scope
        } else {
            by_surface
        }
    }

    pub fn credential(&self) -> &Credential {
        &self.credential
    }

    pub fn kind(&self) -> CredentialKind {
        match &self.credential {
            Credential::ApiKey(_) => CredentialKind::ApiKey,
            Credential::CliToken { .. } => CredentialKind::CliToken,
            Credential::McpOAuth(_) => CredentialKind::McpOAuth,
        }
    }

    /// The key's id, or the OAuth client an MCP token was issued to. CLI tokens carry no id of
    /// their own (the JWT has no session or token id claim).
    pub fn credential_id(&self) -> Option<String> {
        match &self.credential {
            Credential::ApiKey(key) => Some(key.id.to_string()),
            Credential::CliToken { .. } => None,
            Credential::McpOAuth(user) => Some(user.client_id.clone()),
        }
    }

    /// The project a key is bound to. Users have none; they name one per call.
    pub fn key_project(&self) -> Option<Uuid> {
        match &self.credential {
            Credential::ApiKey(key) => Some(key.project_id),
            Credential::CliToken { .. } | Credential::McpOAuth(_) => None,
        }
    }

    /// The user a token was issued to. `None` for keys, which act as themselves.
    pub fn user_id(&self) -> Option<Uuid> {
        match &self.credential {
            Credential::ApiKey(_) => None,
            Credential::CliToken { user_id } => Some(*user_id),
            Credential::McpOAuth(user) => Some(user.user_id),
        }
    }

    /// The person behind the call: the token's user, or the user who created the key.
    pub fn person(&self) -> Option<Uuid> {
        match &self.credential {
            Credential::ApiKey(key) => key.user_id,
            Credential::CliToken { user_id } => Some(*user_id),
            Credential::McpOAuth(user) => Some(user.user_id),
        }
    }

    /// The project the call acts on. A key acts on its own project; a user must name one they
    /// are a member of, checked on every call.
    pub async fn resolve_project(
        &self,
        requested: Option<Uuid>,
        db: &DB,
        cache: &Cache,
    ) -> Result<Uuid, ProjectAccessError> {
        let user_id = match &self.credential {
            Credential::ApiKey(key) => {
                return match requested {
                    Some(requested) if requested != key.project_id => {
                        Err(ProjectAccessError::OtherProject {
                            key_project: key.project_id,
                            requested,
                        })
                    }
                    _ => Ok(key.project_id),
                };
            }
            Credential::CliToken { user_id } => *user_id,
            Credential::McpOAuth(user) => user.user_id,
        };
        let project_id = requested.ok_or(ProjectAccessError::Missing)?;
        match is_user_member_of_project(&db.pool, cache, user_id, project_id).await {
            Ok(true) => Ok(project_id),
            Ok(false) => Err(ProjectAccessError::NotMember(project_id)),
            Err(e) => Err(ProjectAccessError::Internal(e)),
        }
    }

    /// The read policy's actor: keys read as `ApiKey`; users read as `Cli`, since a CLI or MCP
    /// session may be an agent acting for the user (docs/internal/rbac.md).
    pub fn policy_actor(&self) -> Actor {
        match &self.credential {
            Credential::ApiKey(_) => Actor::ApiKey,
            Credential::CliToken { .. } | Credential::McpOAuth(_) => Actor::Cli,
        }
    }

    pub fn audit_actor(&self) -> AuditActor {
        match &self.credential {
            Credential::ApiKey(key) => AuditActor::api_key(key),
            Credential::CliToken { user_id } => AuditActor::User { user_id: *user_id },
            Credential::McpOAuth(user) => AuditActor::User {
                user_id: user.user_id,
            },
        }
    }

    /// Recorded on audit events as `metadata.credential`.
    pub fn audit_credential(&self) -> Value {
        match self.credential_id() {
            Some(id) => json!({ "kind": self.kind().as_str(), "id": id }),
            None => json!({ "kind": self.kind().as_str() }),
        }
    }

    pub fn usage_actor(&self) -> UsageActor {
        match &self.credential {
            Credential::ApiKey(key) => UsageActor::api_key(key),
            Credential::CliToken { user_id } => UsageActor::User(*user_id),
            Credential::McpOAuth(user) => UsageActor::User(user.user_id),
        }
    }
}

fn verdict(allowed: bool) -> &'static str {
    if allowed { "allowed" } else { "denied" }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn api_key(project_id: Uuid, is_ingest_only: bool) -> ProjectApiKey {
        ProjectApiKey {
            id: Uuid::new_v4(),
            project_id,
            name: Some("ci".to_string()),
            hash: String::new(),
            shorthand: "lmnr...abcd".to_string(),
            is_ingest_only,
            expires_at: None,
            user_id: Some(Uuid::new_v4()),
        }
    }

    #[test]
    fn credential_kind_and_id() {
        let key = api_key(Uuid::new_v4(), false);
        let context = AuthContext::new(Credential::ApiKey(key.clone()), Surface::Api);
        assert_eq!(
            context.audit_credential(),
            json!({ "kind": "api_key", "id": key.id.to_string() })
        );
        assert_eq!(context.key_project(), Some(key.project_id));
        assert_eq!(context.user_id(), None);
        assert_eq!(context.person(), key.user_id);

        let user_id = Uuid::new_v4();
        let cli = AuthContext::new(Credential::CliToken { user_id }, Surface::Cli);
        assert_eq!(cli.audit_credential(), json!({ "kind": "cli_token" }));
        assert_eq!(cli.audit_actor(), AuditActor::User { user_id });
        assert_eq!(cli.key_project(), None);

        let mcp = AuthContext::new(
            Credential::McpOAuth(McpUser {
                user_id,
                client_id: "client-1".to_string(),
            }),
            Surface::Mcp,
        );
        assert_eq!(
            mcp.audit_credential(),
            json!({ "kind": "mcp_oauth", "id": "client-1" })
        );
        assert_eq!(mcp.user_id(), Some(user_id));
    }

    /// On every route a surface serves, scopes decide as the surface rule does, so log-only
    /// mode logs nothing. Ingestion routes need `traces:ingest`, which no other route does
    /// (checked by the route coverage test).
    #[test]
    fn scopes_agree_with_the_surface_rule() {
        let project_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let key = |is_ingest_only| Credential::ApiKey(api_key(project_id, is_ingest_only));
        let oauth = Credential::McpOAuth(McpUser {
            user_id,
            client_id: "c".to_string(),
        });
        let callers = [
            AuthContext::new(key(false), Surface::Api),
            AuthContext::new(key(true), Surface::Api),
            AuthContext::new(key(false), Surface::Ingest),
            AuthContext::new(key(true), Surface::Ingest),
            AuthContext::new(key(false), Surface::Mcp),
            AuthContext::new(Credential::CliToken { user_id }, Surface::Cli),
            AuthContext::new(oauth, Surface::Mcp),
        ];
        for caller in &callers {
            let served: &[Scope] = match caller.surface {
                Surface::Ingest => &[Scope::TracesIngest],
                _ => &Scope::ALL[1..],
            };
            assert_eq!(Scope::ALL[0], Scope::TracesIngest);
            for scope in served {
                assert_eq!(
                    caller.scopes().contains(*scope),
                    caller.surface_allows(),
                    "{caller:?} {scope:?}"
                );
            }
        }
    }

    /// Where the two disagree (a mis-scoped route), log-only mode keeps today's answer.
    #[test]
    fn log_only_follows_the_surface_rule() {
        assert!(!*SCOPES_ENFORCED);
        let ingest_only = AuthContext::new(
            Credential::ApiKey(api_key(Uuid::new_v4(), true)),
            Surface::Api,
        );
        // Scope says yes, surface says no: an Api route wrongly declaring `traces:ingest`.
        assert!(!ingest_only.authorize(Scope::TracesIngest, || "POST /v1/mis-scoped"));

        let ingesting = AuthContext::new(
            Credential::ApiKey(api_key(Uuid::new_v4(), true)),
            Surface::Ingest,
        );
        // Scope says no, surface says yes: an ingestion route wrongly declaring another scope.
        assert!(ingesting.authorize(Scope::TracesRead, || "POST /v1/mis-scoped"));
    }
}

//! Who is calling the public API. Every credential the API accepts (project API keys, CLI user
//! tokens, MCP OAuth tokens) verifies into one [`AuthContext`], which decides who the caller is,
//! which project a call may act on, and how the caller is recorded in the audit log.

use serde_json::{Value, json};
use uuid::Uuid;

use super::{cli_user::is_user_member_of_project, mcp_oauth::McpUser};
use crate::{
    access_policy::Actor,
    audit::{AuditActor, AuditSource},
    cache::Cache,
    db::{DB, project_api_keys::ProjectApiKey},
    posthog::UsageActor,
};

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
    pub fn new(credential: Credential) -> Self {
        Self { credential }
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

    /// The surface a `/v1` audit event came from. Users reach the same routes as keys, so the
    /// path can't tell.
    pub fn audit_source(&self) -> AuditSource {
        match &self.credential {
            Credential::ApiKey(_) => AuditSource::Api,
            Credential::CliToken { .. } => AuditSource::Cli,
            Credential::McpOAuth(_) => AuditSource::Mcp,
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
        let context = AuthContext::new(Credential::ApiKey(key.clone()));
        assert_eq!(
            context.audit_credential(),
            json!({ "kind": "api_key", "id": key.id.to_string() })
        );
        assert_eq!(context.audit_source(), AuditSource::Api);
        assert_eq!(context.key_project(), Some(key.project_id));
        assert_eq!(context.user_id(), None);
        assert_eq!(context.person(), key.user_id);

        let user_id = Uuid::new_v4();
        let cli = AuthContext::new(Credential::CliToken { user_id });
        assert_eq!(cli.audit_credential(), json!({ "kind": "cli_token" }));
        assert_eq!(cli.audit_actor(), AuditActor::User { user_id });
        assert_eq!(cli.audit_source(), AuditSource::Cli);
        assert_eq!(cli.key_project(), None);

        let mcp = AuthContext::new(Credential::McpOAuth(McpUser {
            user_id,
            client_id: "client-1".to_string(),
        }));
        assert_eq!(
            mcp.audit_credential(),
            json!({ "kind": "mcp_oauth", "id": "client-1" })
        );
        assert_eq!(mcp.user_id(), Some(user_id));
    }
}

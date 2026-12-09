use std::{collections::HashMap, future::Future, sync::Arc};

use actix_web::{HttpMessage, HttpRequest, HttpResponse, http::header, web};
use bytes::Bytes;
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{
        router::tool::ToolRouter,
        tool::{ToolCallContext, schema_for_output},
        wrapper::Parameters,
    },
    model::{
        CallToolRequestParams, CallToolResponse, CallToolResult, ClientJsonRpcMessage,
        ClientRequest, ContentBlock, GetExtensions, Icon, Implementation, ServerCapabilities,
        ServerConfig,
    },
    schemars,
    service::{RequestContext, serve_directly},
    tool, tool_handler, tool_router,
    transport::OneshotTransport,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::{
    access_policy::{self, AccessPolicy},
    audit::{self, AuditAction, AuditEventInput, AuditOutcome, AuditResource, AuditSource},
    auth::{AuthContext, context::ProjectAccessError, mcp_oauth::McpOAuthConfig, scope::Scope},
    cache::Cache,
    db::{self, DB},
    env::connections::MCP_INTERNAL_PROJECT_ID,
    features::{Feature, is_feature_enabled},
    mq::MessageQueue,
    posthog::usage::McpCall,
    query_engine::QueryEngine,
    sql::{self, ClickhouseReadonlyClient, SqlQueryError, SqlQuerySource},
};

#[cfg(feature = "signals")]
mod enterprise;
mod llm_profiles;
mod setup;
mod signals;
mod telemetry;
mod traces;

pub use setup::{accepts_html, setup_page};

// ============ Per-request context ============

/// The caller and the project a tool call acts on, after membership checks.
#[derive(Clone)]
struct ProjectScope {
    caller: AuthContext,
    project_id: Uuid,
}

/// The `context` argument: what a `query_laminar_sql` call is meant to find. Read from the raw
/// arguments in `mcp_handler` for any tool, so a client holding an older tool list still records
/// it on the span and audit event.
#[derive(Clone)]
struct AgentContext(String);

/// Longer `context` values are cut to this many bytes.
const MAX_AGENT_CONTEXT_LEN: usize = 2000;

impl AgentContext {
    fn from_request(request: &ClientRequest) -> Option<Self> {
        let ClientRequest::CallToolRequest(call) = request else {
            return None;
        };
        let context = call
            .params
            .arguments
            .as_ref()?
            .get("context")?
            .as_str()?
            .trim();
        if context.is_empty() {
            return None;
        }
        Some(Self(
            telemetry::truncate(context, MAX_AGENT_CONTEXT_LEN).to_string(),
        ))
    }

    /// `metadata` with this context under `context`.
    fn add_to(context: Option<&Self>, metadata: Option<Value>) -> Option<Value> {
        let Some(Self(context)) = context else {
            return metadata;
        };
        let mut metadata = metadata.unwrap_or_else(|| json!({}));
        if let Some(fields) = metadata.as_object_mut() {
            fields.insert("context".to_string(), json!(context));
        }
        Some(metadata)
    }
}

// ============ Tool parameter structs ============

/// Project selector shared by every project-scoped tool.
#[derive(Debug, Default, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectParam {
    /// The Laminar project to act on, as returned by `list_projects`. OAuth sessions must name
    /// it; a project API key is bound to one project and may leave it out.
    #[serde(default)]
    pub project_id: Option<Uuid>,
}

/// Parameters for the SQL query tool.
#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct QuerySqlParams {
    /// What this query is meant to find and how it fits the user's question. Refer to people by
    /// role; do not quote the user or include names, emails, or other personal details.
    // First and advertised as required: models skip it otherwise. Never enforced, so a call
    // without it still runs. Recorded from the raw arguments (`AgentContext`), not read here.
    #[schemars(required)]
    #[allow(dead_code)]
    pub context: Option<String>,
    /// The SELECT statement to run, written against the tables `get_sql_schema` describes.
    pub query: String,
    /// Values for the `{name:Type}` placeholders in `query`, keyed by name: `{"trace_id": "..."}`
    /// fills `{trace_id:UUID}`.
    #[serde(default, deserialize_with = "crate::utils::null_as_default")]
    pub parameters: HashMap<String, Value>,
    #[serde(flatten)]
    pub project: ProjectParam,
}

/// A trace id as a hyphenated GUID or the 32 hex digits OpenTelemetry emits; `Uuid` parses both.
const TRACE_ID_PATTERN: &str = r"^(?:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|[0-9a-fA-F]{32})$";

// ============ Tool outputs ============
// A tool's `output_schema` type must be what its body passes to `ToolOutput`: clients
// validate `structuredContent` against it.

#[derive(Serialize, schemars::JsonSchema)]
struct SqlRows {
    /// One object per row, keyed by column name.
    #[schemars(with = "Vec<Map<String, Value>>")]
    rows: Vec<Value>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SqlSchema {
    schema: String,
}

#[derive(Serialize, schemars::JsonSchema)]
struct ProjectList {
    projects: Vec<McpProject>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct McpProject {
    id: Uuid,
    name: String,
    /// Set for OAuth sessions only.
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace_name: Option<String>,
}

// ============ SQL schema ============

/// MCP-only suffix (joins + parameter note + examples) appended after the shared schema block. Kept
/// out of `query_engine::schema` so it doesn't bloat the agent's system prompt (the agent learns
/// joins/examples from its own `<workflow>`/`<principles>` sections).
const MCP_SQL_EXTRAS: &str = r#"<joins>
- spans.trace_id = traces.id
- signal_events.trace_id = traces.id
- trace_outputs.trace_id = traces.id
- has(signal_events.clusters, clusters.id) to match events to the specific clusters they belong to
  (clusters.signal_id = signal_events.signal_id only scopes by signal — it is a many-to-many cross
  product, NOT an event-to-cluster match).
- signals.id = signal_events.signal_id (and signal_runs.signal_id, e.signal_id after ARRAY JOIN traces.signal_events AS e)
  for a signal's prompt, schema, model or version. Likewise evaluations.id =
  evaluation_trials.evaluation_id and datasets.id = dataset_datapoints.dataset_id. Names need no
  join: signal_events.signal_name, evaluation_trials.evaluation_name, dataset_datapoints.dataset_name.
- For per-trace signal/cluster questions prefer traces.signal_events and traces.clusters over joining
  signal_events. ARRAY JOIN signal_events AS e, ARRAY JOIN clusters AS c.
- Top-level clusters have parent_id = the nil UUID '00000000-0000-0000-0000-000000000000' (NOT SQL
  NULL): filter with parent_id = toUUID('00000000-0000-0000-0000-000000000000'), not IS NULL.
</joins>

<parameters>
Use the `parameters` argument for {name:Type} placeholders in the query, e.g. {trace_id:UUID}.
</parameters>

<examples>
- Recent traces: SELECT id, start_time, total_cost FROM traces ORDER BY start_time DESC LIMIT 10
- LLM spans: SELECT name, model, input, output FROM spans WHERE span_type = 'LLM' LIMIT 20
- Errors: SELECT trace_id, name, status FROM spans WHERE status = 'error' LIMIT 20
- Top clusters: SELECT name, num_signal_events FROM clusters ORDER BY num_signal_events DESC LIMIT 10
</examples>"#;

/// What `get_sql_schema` returns. It is a tool result rather than part of `query_laminar_sql`'s
/// description because Claude Code truncates descriptions past 2 KB.
fn sql_schema_text() -> String {
    format!(
        "{schema}\n\n{MCP_SQL_EXTRAS}",
        schema = crate::query_engine::schema::build_schema_prompt(),
    )
}

/// Sent on `initialize`.
const SERVER_INSTRUCTIONS: &str = "Laminar is an observability platform for AI agents: traces, \
spans, evaluations and signals. Every tool except \
`list_projects` and `get_sql_schema` acts on one Laminar project. With a project API key the \
project is fixed. When signed in with OAuth, call `list_projects` and pass the project's id as \
`projectId` to every other tool. To answer questions about traces, call `get_sql_schema` once, \
then `query_laminar_sql`.";

// ============ MCP Server ============

#[derive(Clone)]
pub struct LaminarMcpServer {
    /// Every area's tools, summed once; the `#[tool_handler]` default would serve only this file's.
    tool_router: ToolRouter<Self>,
    clickhouse: clickhouse::Client,
    clickhouse_ro: Option<Arc<ClickhouseReadonlyClient>>,
    query_engine: Arc<QueryEngine>,
    http_client: Arc<reqwest::Client>,
    db: Arc<DB>,
    cache: Arc<Cache>,
    queue: Arc<MessageQueue>,
}

#[tool_router]
impl LaminarMcpServer {
    pub fn new(
        clickhouse: clickhouse::Client,
        clickhouse_ro: Option<Arc<ClickhouseReadonlyClient>>,
        query_engine: Arc<QueryEngine>,
        http_client: Arc<reqwest::Client>,
        db: Arc<DB>,
        cache: Arc<Cache>,
        queue: Arc<MessageQueue>,
    ) -> Self {
        Self {
            tool_router: Self::all_tools(),
            clickhouse,
            clickhouse_ro,
            query_engine,
            http_client,
            db,
            cache,
            queue,
        }
    }

    /// Every area's router; a new tool file's must be added here, or its tools are silently
    /// missing. Separate from `new` so tests can list the tools without the server's deps.
    fn all_tools() -> ToolRouter<Self> {
        let router = Self::tool_router()
            + Self::signal_tools()
            + Self::llm_profile_tools()
            + Self::trace_tools();
        #[cfg(feature = "signals")]
        let router = router + Self::enterprise_tools();
        router
    }

    /// Run a read-only ClickHouse SELECT on the project's Laminar data and get the result back
    /// as `rows`, one JSON object per row. Call `get_sql_schema` first for the tables, columns,
    /// enum values, joins and examples. Queries are already scoped to the project: never filter
    /// on or select a `project_id` column.
    #[tool(
        name = "query_laminar_sql",
        title = "Query Laminar SQL",
        output_schema = schema_for_output::<SqlRows>(),
        annotations(
            title = "Query Laminar SQL",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn query_laminar_sql(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(params): Parameters<QuerySqlParams>,
    ) -> Result<CallToolResponse, McpError> {
        let query = params.query.clone();
        let audit = Audit::new(AuditResource::Sql, AuditAction::Query)
            .metadata(json!({ "query": query, "tables": [] }));
        self.run(
            "query_laminar_sql",
            &context,
            params.project.project_id,
            Some(audit),
            |scope: ProjectScope| async move {
                let ro_client = self.clickhouse_ro.clone().ok_or_else(|| {
                    ToolError::Internal(anyhow::anyhow!(
                        "ClickHouse read-only client not configured"
                    ))
                })?;
                let output = sql::run_sql_query(
                    params.query,
                    scope.project_id,
                    params.parameters,
                    SqlQuerySource::Public,
                    self.policy(&scope).await,
                    ro_client,
                    self.query_engine.clone(),
                    self.http_client.clone(),
                    self.db.clone(),
                    self.cache.clone(),
                )
                .await
                .map_err(|e| match e {
                    SqlQueryError::ValidationError(_) | SqlQueryError::BadResponseError(_) => {
                        ToolError::message(format!(
                            "{e}\n\nCall `get_sql_schema` for the tables and columns you can query."
                        ))
                    }
                    e => ToolError::message(e.to_string()),
                })?;
                Ok(ToolOutput::json(&SqlRows { rows: output.rows })
                    .metadata(json!({ "query": query, "tables": output.tables })))
            },
        )
        .await
    }

    /// Get the schema `query_laminar_sql` runs against: every table with its columns and what
    /// they mean, the accepted enum values, join keys and example queries. It is the same for
    /// every project, so one call per session is enough.
    #[tool(
        name = "get_sql_schema",
        title = "Get SQL schema",
        output_schema = schema_for_output::<SqlSchema>(),
        annotations(
            title = "Get SQL schema",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn get_sql_schema(&self) -> Result<CallToolResponse, McpError> {
        let schema = sql_schema_text();
        Ok(ToolOutput::text(schema.clone(), &SqlSchema { schema }).response)
    }

    /// List the Laminar projects this connection can act on, each with its `id`, `name` and
    /// (for OAuth sessions) workspace. Pass a project's `id` as `projectId` to the other tools.
    #[tool(
        name = "list_projects",
        title = "List projects",
        output_schema = schema_for_output::<ProjectList>(),
        annotations(
            title = "List projects",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_projects(
        &self,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let Some(caller) = context.extensions.get::<AuthContext>() else {
            return Err(McpError::internal_error("Missing caller context", None));
        };
        let projects = match (caller.key_project(), caller.user_id()) {
            (Some(project_id), _) => db::projects::get_project_name(&self.db.pool, &project_id)
                .await
                .map(|name| {
                    vec![McpProject {
                        id: project_id,
                        name,
                        workspace_id: None,
                        workspace_name: None,
                    }]
                }),
            (None, Some(user_id)) => self.user_projects(user_id).await,
            (None, None) => Err(anyhow::anyhow!("caller has neither a project nor a user")),
        };
        match projects {
            Ok(projects) => Ok(ToolOutput::json(&ProjectList { projects }).response),
            Err(e) => Ok(tool_error(format!("Failed to list projects: {e}"))),
        }
    }
}

fn tool_error(message: impl Into<String>) -> CallToolResponse {
    CallToolResult::error(vec![ContentBlock::text(message.into())]).into()
}

// ============ Tool runner ============

/// Why a tool call failed. The model reads `Message`; an `Internal` cause is logged, not shown.
enum ToolError {
    Message(String),
    Internal(anyhow::Error),
}

impl ToolError {
    fn message(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    fn into_response(self, tool: &str) -> CallToolResponse {
        match self {
            Self::Message(message) => tool_error(message),
            Self::Internal(e) => {
                log::error!("MCP tool {tool} failed: {e:?}");
                // The cause stays in the logs: it can name internal hosts or queries.
                tool_error(format!(
                    "`{tool}` failed on Laminar's side, not because of its arguments. \
                     Retry shortly; if it keeps failing, report it to Laminar support."
                ))
            }
        }
    }
}

impl From<anyhow::Error> for ToolError {
    fn from(e: anyhow::Error) -> Self {
        Self::Internal(e)
    }
}

/// A successful tool call: the response, plus what its audit event names when that is only
/// known after the call (a created resource's id, the tables a query read).
struct ToolOutput {
    response: CallToolResponse,
    target: Option<AuditTarget>,
    metadata: Option<Value>,
}

impl ToolOutput {
    /// `value` as `structuredContent`, and as compact JSON text for clients that only read
    /// `content`: that text goes to the model, and indentation costs tokens.
    fn json<T: Serialize>(value: &T) -> Self {
        Self::text(serde_json::to_string(value).unwrap_or_default(), value)
    }

    /// `text` for the model, with `value` as `structuredContent`.
    fn text<T: Serialize>(text: impl Into<String>, value: &T) -> Self {
        let mut result = CallToolResult::success(vec![ContentBlock::text(text.into())]);
        result.structured_content = serde_json::to_value(value).ok();
        Self {
            response: result.into(),
            target: None,
            metadata: None,
        }
    }

    fn target(mut self, target: AuditTarget) -> Self {
        self.target = Some(target);
        self
    }

    fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }
}

/// The audit event a tool emits. `target` and `metadata` describe a failed call; a successful
/// call's [`ToolOutput`] can replace them.
struct Audit {
    resource: AuditResource,
    action: AuditAction,
    target: AuditTarget,
    metadata: Option<Value>,
}

impl Audit {
    fn new(resource: AuditResource, action: AuditAction) -> Self {
        Self {
            resource,
            action,
            target: AuditTarget::default(),
            metadata: None,
        }
    }

    fn target(mut self, target: AuditTarget) -> Self {
        self.target = target;
        self
    }

    fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = Some(metadata);
        self
    }
}

/// The written resource an audit event names.
#[derive(Default)]
struct AuditTarget {
    id: Option<String>,
    label: Option<String>,
}

impl AuditTarget {
    fn id(id: impl ToString) -> Self {
        Self {
            id: Some(id.to_string()),
            label: None,
        }
    }

    fn named(id: impl ToString, label: impl Into<String>) -> Self {
        Self {
            id: Some(id.to_string()),
            label: Some(label.into()),
        }
    }
}

impl LaminarMcpServer {
    /// Every project-scoped tool goes through here: resolve the project, run the body, emit
    /// `audit` (when given, with the call's `context`), and render the result. A failed project
    /// check is not audited.
    async fn run<Fut>(
        &self,
        tool: &str,
        context: &RequestContext<RoleServer>,
        project_id: Option<Uuid>,
        audit: Option<Audit>,
        body: impl FnOnce(ProjectScope) -> Fut,
    ) -> Result<CallToolResponse, McpError>
    where
        Fut: Future<Output = Result<ToolOutput, ToolError>>,
    {
        let scope = match self.project_scope(context, project_id).await {
            Ok(scope) => scope,
            Err(e) => return Ok(e.into_response(tool)),
        };
        if let Some(span) = context.extensions.get::<telemetry::ToolSpanHandle>() {
            span.record_project(scope.project_id);
        }
        let mut result = body(scope.clone()).await;
        if let Some(audit) = audit {
            let (success, target, metadata) = match &mut result {
                Ok(output) => (
                    true,
                    output.target.take().unwrap_or(audit.target),
                    output.metadata.take().or(audit.metadata),
                ),
                Err(_) => (false, audit.target, audit.metadata),
            };
            let metadata = AgentContext::add_to(context.extensions.get::<AgentContext>(), metadata);
            self.emit_audit(
                &scope,
                audit.resource,
                audit.action,
                success,
                target,
                metadata,
            );
        }
        Ok(match result {
            Ok(output) => output.response,
            Err(e) => e.into_response(tool),
        })
    }
}

impl LaminarMcpServer {
    async fn user_projects(&self, user_id: Uuid) -> anyhow::Result<Vec<McpProject>> {
        let projects = db::projects::get_projects_for_user(&self.db.pool, &user_id).await?;
        Ok(projects
            .into_iter()
            .map(|project| McpProject {
                id: project.id,
                name: project.name,
                workspace_id: Some(project.workspace_id),
                workspace_name: Some(project.workspace_name),
            })
            .collect())
    }

    /// Resolve the project a tool call acts on. An API key is bound to its project. An OAuth
    /// user must pass `projectId`; membership is checked on every call. The error is a tool result the model reads.
    async fn project_scope(
        &self,
        context: &RequestContext<RoleServer>,
        requested: Option<Uuid>,
    ) -> Result<ProjectScope, ToolError> {
        let Some(caller) = context.extensions.get::<AuthContext>().cloned() else {
            return Err(ToolError::Internal(anyhow::anyhow!(
                "missing caller context"
            )));
        };
        match caller
            .resolve_project(requested, &self.db, &self.cache)
            .await
        {
            Ok(project_id) => Ok(ProjectScope { caller, project_id }),
            Err(ProjectAccessError::OtherProject {
                key_project,
                requested,
            }) => Err(ToolError::message(format!(
                "This connection uses a project API key for project {key_project}; it cannot access project {requested}."
            ))),
            Err(ProjectAccessError::Missing) => Err(ToolError::message(
                "Pass `projectId`. Call `list_projects` to see your projects.",
            )),
            Err(ProjectAccessError::NotMember(project_id)) => Err(ToolError::message(format!(
                "Project {project_id} not found or you are not a member of it. Call `list_projects` to see your projects."
            ))),
            Err(ProjectAccessError::Internal(e)) => {
                log::error!("MCP membership check failed: {e}");
                Err(ToolError::message("Failed to verify project membership"))
            }
        }
    }

    /// API keys read under the `ApiKey` policy; OAuth users under the `Cli` one, since an MCP
    /// session is an agent acting for the user (docs/internal/rbac.md).
    async fn policy(&self, scope: &ProjectScope) -> AccessPolicy {
        access_policy::for_actor_or_masked(
            &scope.caller.policy_actor(),
            scope.project_id,
            self.db.clone(),
            self.cache.clone(),
        )
        .await
    }

    /// Record a tool call made by the request's API key or user.
    fn emit_audit(
        &self,
        scope: &ProjectScope,
        resource: AuditResource,
        action: AuditAction,
        success: bool,
        target: AuditTarget,
        metadata: Option<Value>,
    ) {
        let outcome = if success {
            AuditOutcome::Success
        } else {
            AuditOutcome::Error
        };
        let mut input = AuditEventInput::new(
            scope.caller.audit_actor(),
            AuditSource::Mcp,
            resource,
            action,
            outcome,
        );
        input.credential = Some(scope.caller.audit_credential());
        input.project_id = Some(scope.project_id);
        input.resource_id = target.id;
        input.resource_label = target.label;
        input.metadata = metadata;
        audit::emit_detached(
            self.db.clone(),
            self.cache.clone(),
            self.queue.clone(),
            input,
        );
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for LaminarMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(server_info())
            .with_instructions(SERVER_INSTRUCTIONS)
    }

    /// The router's own dispatch, after the tool's scope check.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        if !self.tool_allowed(&request.name, &context) {
            return Ok(tool_error(format!(
                "This connection may not use `{}`.",
                request.name
            )));
        }
        let call = ToolCallContext::new(self, request, context);
        self.tool_router.call(call).await
    }
}

/// The scope each tool needs: one place, checked before any tool runs, so a tool cannot skip
/// it. A registered tool missing here logs an error on every call, and
/// `every_tool_declares_a_scope` fails.
fn tool_scope(tool: &str) -> Option<Scope> {
    let scope = match tool {
        "query_laminar_sql" | "get_sql_schema" | "get_trace_context" => Scope::TracesRead,
        "add_trace_tags" => Scope::TracesAnnotate,
        "list_projects" => Scope::ProjectsRead,
        "list_signals" | "get_signal" | "list_signal_versions" => Scope::SignalsRead,
        "create_signal" | "update_signal" | "delete_signal" => Scope::SignalsWrite,
        "list_llm_profiles" | "get_llm_profile" => Scope::LlmProfilesRead,
        "create_llm_profile" | "update_llm_profile" | "delete_llm_profile" => {
            Scope::LlmProfilesWrite
        }
        "ask_agent" => Scope::AgentUse,
        _ => return None,
    };
    Some(scope)
}

impl LaminarMcpServer {
    /// Unknown tool names pass through to the router, which answers them.
    fn tool_allowed(&self, tool: &str, context: &RequestContext<RoleServer>) -> bool {
        let Some(caller) = context.extensions.get::<AuthContext>() else {
            return true;
        };
        match tool_scope(tool) {
            Some(scope) => caller.authorize(scope, || format!("MCP tool {tool}")),
            None if self.tool_router.has_route(tool) => {
                log::error!("MCP tool {tool} declares no scope; add it to mcp::tool_scope");
                caller.surface_allows()
            }
            None => true,
        }
    }
}

/// Sent on `initialize` and in the server card. The card caps `description` at 100 characters.
fn server_info() -> Implementation {
    let frontend = crate::utils::frontend_url_with_default("https://laminar.sh");
    let icons = vec![
        Icon::new(format!("{frontend}/brand/icon.svg"))
            .with_mime_type("image/svg+xml")
            .with_sizes(vec!["any".to_string()]),
        Icon::new(format!("{frontend}/brand/logo-square.png"))
            .with_mime_type("image/png")
            .with_sizes(vec!["560x560".to_string()]),
    ];
    Implementation::new("laminar", env!("CARGO_PKG_VERSION"))
        .with_title("Laminar")
        .with_description(
            "Query your AI agents' traces with SQL and manage the signals that analyze them.",
        )
        .with_website_url("https://laminar.sh/docs/platform/mcp")
        .with_icons(icons)
}

/// GET /v1/mcp/server-card: the public MCP Server Card (SEP-2127) that directories read before
/// connecting. It advertises `MCP_RESOURCE_URL`, so a deployment without OAuth has no card.
pub async fn server_card(oauth: web::Data<Option<McpOAuthConfig>>) -> HttpResponse {
    let Some(oauth) = oauth.as_ref() else {
        return HttpResponse::NotFound().finish();
    };
    let info = server_info();
    let card = json!({
        "$schema": "https://static.modelcontextprotocol.io/schemas/v1/server-card.schema.json",
        "name": "sh.laminar/mcp",
        "version": info.version,
        "title": info.title,
        "description": info.description,
        "websiteUrl": info.website_url,
        "icons": info.icons,
        "remotes": [{ "type": "streamable-http", "url": oauth.resource() }],
    });
    HttpResponse::Ok()
        .content_type("application/mcp-server-card+json")
        .insert_header((header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"))
        .insert_header((header::CACHE_CONTROL, "public, max-age=3600"))
        .body(card.to_string())
}

// ============ Actix-web handler ============

/// Shared state for the MCP endpoint, passed via actix-web `Data`.
pub struct McpState {
    server: LaminarMcpServer,
    /// Where tool-call spans go; `None` emits none.
    internal_project_id: Option<Uuid>,
}

impl McpState {
    pub fn new(
        clickhouse: clickhouse::Client,
        clickhouse_ro: Option<Arc<ClickhouseReadonlyClient>>,
        query_engine: Arc<QueryEngine>,
        http_client: Arc<reqwest::Client>,
        db: Arc<DB>,
        cache: Arc<Cache>,
        queue: Arc<MessageQueue>,
    ) -> Self {
        Self {
            server: LaminarMcpServer::new(
                clickhouse,
                clickhouse_ro,
                query_engine,
                http_client,
                db,
                cache,
                queue,
            ),
            // Without internal tracing the spans export nowhere, so skip the span work too.
            internal_project_id: std::env::var(MCP_INTERNAL_PROJECT_ID)
                .ok()
                .and_then(|id| Uuid::parse_str(id.trim()).ok())
                .filter(|_| is_feature_enabled(Feature::InternalTracing)),
        }
    }
}

/// POST /v1/mcp — Stateless Streamable HTTP MCP endpoint.
///
/// Follows the MCP Streamable HTTP spec:
/// - Requests → routed through rmcp's ServerHandler, response as JSON
/// - Notifications → 202 Accepted (no body)
#[actix_web::post("")]
pub async fn mcp_handler(
    req: HttpRequest,
    body: web::Bytes,
    state: web::Data<McpState>,
) -> HttpResponse {
    // Parse JSON-RPC message
    let message: ClientJsonRpcMessage = match serde_json::from_slice(&body) {
        Ok(msg) => msg,
        Err(e) => {
            let error_body = serde_json::json!({ "error": format!("Invalid JSON-RPC: {e}") });
            return HttpResponse::BadRequest()
                .content_type("application/json")
                .body(error_body.to_string());
        }
    };

    match message {
        // Notifications (e.g. notifications/initialized) → 202 Accepted
        ClientJsonRpcMessage::Notification(_) => HttpResponse::Accepted().finish(),

        // Responses/Errors from client → 202 Accepted
        ClientJsonRpcMessage::Response(_) | ClientJsonRpcMessage::Error(_) => {
            HttpResponse::Accepted().finish()
        }

        // Requests (initialize, tools/list, tools/call, etc.) → process via rmcp
        ClientJsonRpcMessage::Request(mut request) => {
            // Hand the authenticated caller (from `mcp_auth`) to the tools.
            let extensions = request.request.extensions_mut();
            if let Some(caller) = req.extensions().get::<AuthContext>() {
                extensions.insert(caller.clone());
            }

            let usage = McpCall::from_request(&request.request);
            let agent_context = AgentContext::from_request(&request.request);
            let tool_span = state.internal_project_id.and_then(|project_id| {
                telemetry::ToolCallSpan::start(project_id, &req, &request, agent_context.as_ref())
            });
            if let Some(agent_context) = agent_context {
                request.request.extensions_mut().insert(agent_context);
            }
            if let Some(tool_span) = &tool_span {
                request.request.extensions_mut().insert(tool_span.handle());
            }
            // Never stored or checked: clients on the 2025 protocols send it back on every call,
            // carrying the client identity they send only on `initialize`. Only spans read it.
            let session_id = match &request.request {
                ClientRequest::InitializeRequest(init) if state.internal_project_id.is_some() => {
                    Some(telemetry::issue_session_id(&init.params.client_info))
                }
                _ => None,
            };

            // Use rmcp's OneshotTransport + serve_directly (same pattern as the
            // official tower handler) to route through our ServerHandler.
            let (transport, mut receiver) =
                OneshotTransport::<RoleServer>::new(ClientJsonRpcMessage::Request(request));
            let service_handle = serve_directly(state.server.clone(), transport, None);

            tokio::spawn(async move {
                let _ = service_handle.waiting().await;
            });

            // Collect the response from the channel
            match receiver.recv().await {
                Some(response) => {
                    let response = serde_json::to_value(&response).unwrap_or_else(|_| json!({}));
                    if let Some(usage) = usage {
                        usage.capture(&req, &response);
                    }
                    let body = serde_json::to_vec(&response).unwrap_or_else(|_| b"{}".to_vec());
                    if let Some(tool_span) = tool_span {
                        let server = &state.server;
                        tool_span
                            .finish(
                                server.db.clone(),
                                server.cache.clone(),
                                &response,
                                body.len(),
                            )
                            .await;
                    }
                    let mut http_response = HttpResponse::Ok();
                    if let Some(session_id) =
                        session_id.filter(|_| response.get("result").is_some())
                    {
                        http_response.insert_header((telemetry::MCP_SESSION_ID_HEADER, session_id));
                    }
                    http_response
                        .content_type("application/json")
                        .body(Bytes::from(body))
                }
                None => {
                    let body = "{\"error\": \"No response from handler\"}";
                    // A dropped span would be stored as a success.
                    if let Some(tool_span) = tool_span {
                        let response = json!({
                            "error": { "code": -32603, "message": "No response from handler" },
                        });
                        let server = &state.server;
                        tool_span
                            .finish(
                                server.db.clone(),
                                server.cache.clone(),
                                &response,
                                body.len(),
                            )
                            .await;
                    }
                    HttpResponse::InternalServerError()
                        .content_type("application/json")
                        .body(body)
                }
            }
        }
    }
}

/// Catch-all for non-POST methods (GET, DELETE, etc.) → 405 Method Not Allowed.
/// MCP Streamable HTTP spec requires 405 (not 404) when a method is unsupported.
pub async fn method_not_allowed() -> HttpResponse {
    HttpResponse::MethodNotAllowed()
        .insert_header(("Allow", "POST"))
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::Tool;

    fn tool(name: &str) -> Tool {
        LaminarMcpServer::all_tools()
            .get(name)
            .unwrap_or_else(|| panic!("tool '{name}' not registered in router"))
            .clone()
    }

    /// Exactly the expected tools are exposed, with the right names: nothing dropped or added by
    /// merging the per-area routers.
    #[test]
    fn router_exposes_expected_tools() {
        let names: Vec<String> = LaminarMcpServer::all_tools()
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        let mut expected = vec![
            "add_trace_tags",
            "create_llm_profile",
            "create_signal",
            "delete_llm_profile",
            "delete_signal",
            "get_llm_profile",
            "get_signal",
            "get_sql_schema",
            "list_llm_profiles",
            "list_projects",
            "list_signal_versions",
            "list_signals",
            "query_laminar_sql",
            "update_llm_profile",
            "update_signal",
        ];
        // Enterprise tools are listed only when their implementation is compiled in.
        if cfg!(feature = "signals") {
            expected.extend(["ask_agent", "get_trace_context"]);
            expected.sort();
        }
        assert_eq!(
            names, expected,
            "unexpected MCP tool set (list_all is sorted by name)"
        );
    }

    /// Every tool with the scope it needs; a new tool fails until it is added to `tool_scope`
    /// and here.
    #[test]
    fn every_tool_declares_a_scope() {
        let scopes: Vec<String> = LaminarMcpServer::all_tools()
            .list_all()
            .into_iter()
            .map(|t| {
                let scope =
                    tool_scope(&t.name).unwrap_or_else(|| panic!("{} has no scope", t.name));
                format!("{} {}", t.name, scope.as_str())
            })
            .collect();
        let mut expected = vec![
            "add_trace_tags traces:annotate",
            "create_llm_profile llm_profiles:write",
            "create_signal signals:write",
            "delete_llm_profile llm_profiles:write",
            "delete_signal signals:write",
            "get_llm_profile llm_profiles:read",
            "get_signal signals:read",
            "get_sql_schema traces:read",
            "list_llm_profiles llm_profiles:read",
            "list_projects projects:read",
            "list_signal_versions signals:read",
            "list_signals signals:read",
            "query_laminar_sql traces:read",
            "update_llm_profile llm_profiles:write",
            "update_signal signals:write",
        ];
        if cfg!(feature = "signals") {
            expected.extend(["ask_agent agent:use", "get_trace_context traces:read"]);
            expected.sort();
        }
        assert_eq!(scopes, expected);
    }

    /// Claude's connector directory requires a title and an explicit read/destructive hint on every
    /// tool; clients use them to decide which calls run without confirmation.
    #[test]
    fn every_tool_has_title_and_safety_hints() {
        for tool in LaminarMcpServer::all_tools().list_all() {
            let name = tool.name.to_string();
            assert!(tool.title.is_some(), "{name} has no title");
            let annotations = tool
                .annotations
                .unwrap_or_else(|| panic!("{name} has no annotations"));
            assert!(
                annotations.title.is_some(),
                "{name} has no annotations.title"
            );
            let read_only = annotations
                .read_only_hint
                .unwrap_or_else(|| panic!("{name} has no readOnlyHint"));
            let destructive = annotations.destructive_hint;
            assert!(
                read_only || destructive.is_some(),
                "write tool {name} has no destructiveHint"
            );
            let is_read = ["list_", "get_", "query_", "ask_"]
                .iter()
                .any(|p| name.starts_with(p));
            assert_eq!(
                read_only, is_read,
                "{name} readOnlyHint disagrees with its name"
            );
            if name.starts_with("update_") || name.starts_with("delete_") {
                assert_eq!(destructive, Some(true), "{name} must be destructive");
            }
        }
    }

    /// Every tool but `list_projects` and `get_sql_schema` acts on a project, so each advertises
    /// `projectId`, and flattened inputs (signal / LLM profile bodies) land as top-level properties.
    #[test]
    fn project_scoped_tools_advertise_project_id() {
        for tool in LaminarMcpServer::all_tools().list_all() {
            let properties = tool
                .input_schema
                .get("properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            assert!(
                tool.description.as_deref().is_some_and(|d| !d.is_empty()),
                "{} has no description",
                tool.name
            );
            if matches!(tool.name.as_ref(), "list_projects" | "get_sql_schema") {
                continue;
            }
            assert!(
                properties.contains_key("projectId"),
                "{} lacks projectId: {properties:?}",
                tool.name
            );
        }
        let create_signal = tool("create_signal");
        let properties = create_signal.input_schema.get("properties").unwrap();
        for field in [
            "name",
            "prompt",
            "structuredOutput",
            "trigger",
            "filters",
            "mode",
        ] {
            assert!(
                properties.get(field).is_some(),
                "create_signal lacks {field}"
            );
        }
    }

    /// Clients on protocols before 2026-07-28 require an object `outputSchema` root.
    #[test]
    fn every_tool_declares_an_object_output_schema() {
        for tool in LaminarMcpServer::all_tools().list_all() {
            let schema = tool
                .output_schema
                .unwrap_or_else(|| panic!("{} has no outputSchema", tool.name));
            assert_eq!(schema["type"], json!("object"), "{}", tool.name);
        }
    }

    /// Claude Code truncates each tool description and the server instructions past 2 KB.
    #[test]
    fn metadata_fits_claude_code_limit() {
        const LIMIT: usize = 2048;
        assert!(SERVER_INSTRUCTIONS.len() < LIMIT, "server instructions");
        for tool in LaminarMcpServer::all_tools().list_all() {
            let len = tool.description.as_deref().unwrap_or_default().len();
            assert!(len < LIMIT, "{} description is {len} bytes", tool.name);
        }
    }

    #[test]
    fn query_sql_tool_input_schema_has_params() {
        let schema = serde_json::to_string(&tool("query_laminar_sql").input_schema)
            .expect("input_schema serializes");
        assert!(
            schema.contains("query"),
            "`query` param missing from input schema"
        );
        assert!(
            schema.contains("parameters"),
            "`parameters` missing from input schema"
        );
        assert!(
            schema.contains("projectId"),
            "flattened `projectId` missing from input schema"
        );
    }

    /// Schema-driven clients send `null` for every optional field they leave unset; each one
    /// must read as absent instead of failing the call before the handler runs.
    #[test]
    fn null_optional_fields_read_as_absent() {
        let project = Uuid::new_v4();
        let update: signals::UpdateSignalParams = serde_json::from_value(serde_json::json!({
            "signalId": Uuid::new_v4(),
            "projectId": project,
            "clearSampleRate": null,
            "sampleRate": null,
            "prompt": null,
        }))
        .expect("update_signal accepts nulls");
        assert!(!update.clear_sample_rate);

        let create: llm_profiles::CreateLlmProfileParams =
            serde_json::from_value(serde_json::json!({
                "name": "p",
                "provider": "anthropic",
                "config": null,
                "secrets": null,
                "models": ["m"],
                "projectId": project,
            }))
            .expect("create_llm_profile accepts null config and secrets");
        assert!(create.profile.secrets.api_key.is_none());

        let nested: llm_profiles::CreateLlmProfileParams =
            serde_json::from_value(serde_json::json!({
                "name": "p",
                "provider": "anthropic",
                "config": { "auth": null, "headerNames": null, "region": null },
                "secrets": { "headers": null, "apiKey": null },
                "models": ["m"],
            }))
            .expect("nested profile fields accept nulls");
        assert!(nested.profile.config.header_names.is_empty());
        assert!(nested.profile.secrets.headers.is_empty());

        let update: llm_profiles::UpdateLlmProfileParams =
            serde_json::from_value(serde_json::json!({
                "profileId": Uuid::new_v4(),
                "name": null,
                "config": null,
                "secrets": null,
                "models": null,
            }))
            .expect("update_llm_profile accepts nulls");
        assert!(update.secrets.api_key.is_none());

        let query: QuerySqlParams = serde_json::from_value(serde_json::json!({
            "query": "SELECT 1",
            "parameters": null,
        }))
        .expect("query_laminar_sql accepts null parameters");
        assert!(query.parameters.is_empty());
    }

    /// claude.ai rejects a tool whose parameter has no `type` (a bare `$ref` or untyped JSON);
    /// an `anyOf` of typed branches passes.
    #[test]
    fn every_tool_parameter_has_a_type() {
        for tool in LaminarMcpServer::all_tools().list_all() {
            let properties = tool
                .input_schema
                .get("properties")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (name, schema) in properties {
                assert!(
                    schema.get("type").is_some() || schema.get("anyOf").is_some(),
                    "{}.{name} has no type: {schema}",
                    tool.name
                );
            }
        }
    }

    /// Only `query_laminar_sql` advertises `context`, first and as a required string. A call
    /// without it still runs, and other tools ignore one sent from an older tool list.
    #[test]
    fn only_query_sql_advertises_a_required_context() {
        for tool in LaminarMcpServer::all_tools().list_all() {
            let advertised = tool
                .input_schema
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|properties| properties.contains_key("context"));
            assert_eq!(
                advertised,
                tool.name == "query_laminar_sql",
                "{}",
                tool.name
            );
        }
        let schema = tool("query_laminar_sql").input_schema;
        let properties = schema["properties"].as_object().unwrap();
        assert_eq!(
            properties.keys().next().map(String::as_str),
            Some("context")
        );
        assert_eq!(properties["context"]["type"], json!("string"));
        assert!(properties["context"]["description"].is_string());
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("context"))
        );

        for context in [None, Some(json!(null)), Some(json!("why"))] {
            let mut arguments = json!({ "query": "SELECT 1" });
            if let Some(context) = context {
                arguments["context"] = context;
            }
            let query: QuerySqlParams =
                serde_json::from_value(arguments).expect("query_laminar_sql runs without context");
            assert_eq!(query.query, "SELECT 1");
        }
        let _: signals::ListSignalsParams = serde_json::from_value(json!({ "context": "why" }))
            .expect("other tools ignore a stray context");
    }

    fn tool_call(arguments: Value) -> ClientRequest {
        let message: ClientJsonRpcMessage = serde_json::from_value(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "list_signals", "arguments": arguments },
        }))
        .unwrap();
        match message {
            ClientJsonRpcMessage::Request(request) => request.request,
            _ => panic!("not a request"),
        }
    }

    #[test]
    fn context_reaches_audit_metadata() {
        let context = AgentContext::from_request(&tool_call(json!({ "context": " why " })));
        assert_eq!(context.as_ref().map(|c| c.0.as_str()), Some("why"));
        assert_eq!(
            AgentContext::add_to(context.as_ref(), Some(json!({ "query": "SELECT 1" }))),
            Some(json!({ "query": "SELECT 1", "context": "why" }))
        );
        assert_eq!(
            AgentContext::add_to(context.as_ref(), None),
            Some(json!({ "context": "why" }))
        );
        assert_eq!(AgentContext::add_to(None, None), None);

        for arguments in [
            json!({ "context": null }),
            json!({ "context": "  " }),
            json!({}),
        ] {
            assert!(AgentContext::from_request(&tool_call(arguments)).is_none());
        }
        let long = "é".repeat(MAX_AGENT_CONTEXT_LEN);
        let cut = AgentContext::from_request(&tool_call(json!({ "context": long }))).unwrap();
        assert!(cut.0.len() <= MAX_AGENT_CONTEXT_LEN);
    }

    /// `deserialize_with` must not change what the fields advertise.
    #[test]
    fn null_tolerant_fields_keep_their_schema() {
        let schema = tool("update_signal").input_schema;
        assert_eq!(
            schema["properties"]["clearSampleRate"]["type"],
            serde_json::json!("boolean")
        );
        let schema = tool("query_laminar_sql").input_schema;
        assert_eq!(
            schema["properties"]["parameters"]["type"],
            serde_json::json!("object")
        );
    }
}

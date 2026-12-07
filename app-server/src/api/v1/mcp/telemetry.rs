//! A TOOL span per `/v1/mcp` tool call, sent to the internal project `MCP_INTERNAL_PROJECT_ID`.
//! Each call is its own trace. Attributes follow the OTel GenAI MCP conventions. Result bodies
//! are never stored: a span's output names records and counts them, and an error keeps its
//! message.

use std::sync::{Arc, OnceLock};

use actix_web::{HttpMessage, HttpRequest, http::header::USER_AGENT};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rmcp::model::{ClientRequest, GetMeta, Implementation, JsonRpcRequest};
use serde_json::{Map, Value, json};
use tracing::info_span;
use uuid::Uuid;

use super::AgentContext;
use crate::{
    auth::mcp_oauth::McpCaller,
    cache::Cache,
    db::DB,
    instrumentation::{
        INTERNAL_TRACING_TARGET,
        spans::{self, InternalSpan, SpanType},
    },
    utils::limits::get_workspace_info_for_project_id,
};

pub(super) const MCP_SESSION_ID_HEADER: &str = "Mcp-Session-Id";
const MCP_PROTOCOL_VERSION_HEADER: &str = "MCP-Protocol-Version";
const TRACEPARENT_HEADER: &str = "traceparent";

/// Client conversation IDs in `_meta`, in the order one is picked as the span's session.
const CONVERSATION_META_KEYS: &[&str] = &[
    "threadId",
    "sessionId",
    "vscode.conversationId",
    "openai/session",
    "com.anthropic/session",
    "gen_ai.conversation.id",
    "antigravity.google/root_conversation_id",
];
/// Other client IDs in `_meta`, recorded as they are.
const ID_META_KEYS: &[&str] = &["callId", "vscode.requestId", "traceparent"];
/// `_meta` objects whose listed fields are recorded. Codex sends its turn metadata as an object
/// or as the same object in a JSON string.
const NESTED_META_FIELDS: &[(&str, &[&str])] = &[
    ("x-codex-turn-metadata", &["turn_id", "model"]),
    (
        "io.modelcontextprotocol/aiInvocation",
        &["turnId", "userIntent"],
    ),
];
/// Codex's per-call ID, recorded as `gen_ai.tool.call.id`.
const META_CALL_ID: &str = "callId";

/// Client IDs are opaque; longer ones are cut before they are stored.
const MAX_ID_LEN: usize = 256;
/// Free-text `_meta` fields (`userIntent`) and error messages are cut to this length.
const MAX_TEXT_LEN: usize = 2000;
/// Client identity fields are cut to this length before they go into a session ID.
const MAX_CLIENT_FIELD_LEN: usize = 64;
/// Tool-input fields that are never stored (LLM profile credentials).
const SECRET_INPUT_FIELDS: &[&str] = &["secrets"];
/// `query_laminar_sql`'s result field: customer data, so only its length is recorded.
const SQL_ROWS_FIELD: &str = "rows";

const PROJECT_ID_METADATA: &str = "project_id";

/// The client's name and version, from `initialize` or the request's `_meta`.
struct ClientIdentity {
    name: String,
    version: String,
}

/// A new `Mcp-Session-Id` for an `initialize` response. It is never stored or checked: a
/// random part keeps sessions apart, and the client identity rides along because clients on
/// the 2025 protocols send it only on `initialize`.
pub(super) fn issue_session_id(client: &Implementation) -> String {
    let encode = |value: &str| URL_SAFE_NO_PAD.encode(truncate(value, MAX_CLIENT_FIELD_LEN));
    format!(
        "{}.{}.{}",
        Uuid::new_v4().simple(),
        encode(&client.name),
        encode(&client.version)
    )
}

fn client_from_session_id(session_id: &str) -> Option<ClientIdentity> {
    let mut parts = session_id.split('.');
    let _random = parts.next()?;
    let mut decode = || {
        let bytes = URL_SAFE_NO_PAD.decode(parts.next()?).ok()?;
        String::from_utf8(bytes).ok()
    };
    let name = decode()?;
    let version = decode()?;
    Some(ClientIdentity { name, version })
}

/// Lets `run` record the project it checked the caller's access to (request extension).
#[derive(Clone, Default)]
pub(super) struct ToolSpanHandle(Arc<OnceLock<Uuid>>);

impl ToolSpanHandle {
    pub(super) fn record_project(&self, project_id: Uuid) {
        let _ = self.0.set(project_id);
    }
}

/// The span of one tool call, open until [`ToolCallSpan::finish`].
pub(super) struct ToolCallSpan {
    span: tracing::Span,
    caller: McpCaller,
    accepted_project: ToolSpanHandle,
}

impl ToolCallSpan {
    /// `None` for anything but `tools/call` or an unauthenticated request.
    pub(super) fn start(
        project_id: Uuid,
        req: &HttpRequest,
        request: &JsonRpcRequest<ClientRequest>,
        agent_context: Option<&AgentContext>,
    ) -> Option<Self> {
        let ClientRequest::CallToolRequest(call) = &request.request else {
            return None;
        };
        let caller = req.extensions().get::<McpCaller>().cloned()?;
        let meta = request.request.get_meta();
        let mcp_session_id = header(req, MCP_SESSION_ID_HEADER);
        let client = meta
            .client_info()
            .map(|info| ClientIdentity {
                name: info.name,
                version: info.version,
            })
            .or_else(|| mcp_session_id.and_then(client_from_session_id));
        let meta = &meta.0.0;

        let tool = call.params.name.as_ref();
        let span = info_span!(
            target: INTERNAL_TRACING_TARGET,
            parent: None,
            "mcp.tool_call",
            otel.name = %format!("tools/call {tool}"),
            otel.kind = "server",
        );
        let mut span = InternalSpan::wrap(span, SpanType::Tool)
            .project(Some(project_id))
            .input(&tool_input(call.params.arguments.as_ref()))
            .metadata_str("auth", auth_kind(&caller));
        if let Some(session_id) = session_id(&caller, meta) {
            span = span.session_id(&session_id);
        }
        if let Some(user_id) = recorded_user_id(&caller) {
            span = span.user_id(&user_id.to_string());
        }
        if let McpCaller::User(user) = &caller {
            span = span.metadata_str("oauth_client_id", &user.client_id);
        }
        if let Some(client) = &client {
            span = span
                .metadata_str("client_name", &client.name)
                .metadata_str("client_version", &client.version);
        }
        let span = span.build();

        spans::set_attr_str(&span, "mcp.method.name", "tools/call");
        spans::set_attr_str(&span, "gen_ai.operation.name", "execute_tool");
        spans::set_attr_str(&span, "gen_ai.tool.name", tool);
        spans::set_attr_str(&span, "jsonrpc.request.id", &request.id.to_string());
        let mut meta_keys: Vec<&str> = meta.keys().map(String::as_str).collect();
        meta_keys.sort_unstable();
        spans::set_attr_str_array(&span, "mcp.meta_keys", &meta_keys);

        let protocol_version = request
            .request
            .get_meta()
            .protocol_version()
            .map(|version| version.to_string())
            .or_else(|| header(req, MCP_PROTOCOL_VERSION_HEADER).map(str::to_string));
        let optional = [
            ("mcp.protocol.version", protocol_version),
            ("mcp.client.name", client.as_ref().map(|c| c.name.clone())),
            (
                "mcp.client.version",
                client.as_ref().map(|c| c.version.clone()),
            ),
            (
                "user_agent.original",
                header(req, USER_AGENT.as_str()).map(str::to_string),
            ),
            ("mcp.session.id", mcp_session_id.map(str::to_string)),
            (
                "mcp.traceparent",
                header(req, TRACEPARENT_HEADER).map(str::to_string),
            ),
            ("mcp.context", agent_context.map(|c| c.0.clone())),
            ("gen_ai.tool.call.id", meta_id(meta.get(META_CALL_ID))),
        ];
        for (key, value) in optional {
            if let Some(value) = value {
                spans::set_attr_str(&span, key, &value);
            }
        }
        for (key, value) in client_meta_ids(meta) {
            spans::set_attr_str(&span, &key, &value);
        }

        Some(Self {
            span,
            caller,
            accepted_project: ToolSpanHandle::default(),
        })
    }

    pub(super) fn handle(&self) -> ToolSpanHandle {
        self.accepted_project.clone()
    }

    /// Record who the call acted for and how it ended, from the serialized JSON-RPC response
    /// and its size, then end the span.
    pub(super) async fn finish(
        self,
        db: Arc<DB>,
        cache: Arc<Cache>,
        response: &Value,
        response_size: usize,
    ) {
        let Self {
            span,
            caller,
            accepted_project,
        } = self;
        // An OAuth caller's `projectId` counts only once `run` accepted it: a rejected id may
        // be another workspace's project.
        let project_id = match &caller {
            McpCaller::ApiKey(key) => Some(key.project_id),
            McpCaller::User(_) => accepted_project.0.get().copied(),
        };
        if let Some(project_id) = project_id {
            spans::set_metadata_str(&span, PROJECT_ID_METADATA, &project_id.to_string());
            match get_workspace_info_for_project_id(db, cache, project_id).await {
                Ok(Some(info)) => {
                    spans::set_metadata_str(&span, "workspace_id", &info.workspace_id.to_string())
                }
                Ok(None) => {}
                Err(e) => log::warn!("MCP span: workspace lookup for {project_id} failed: {e}"),
            }
        }

        spans::set_attr_i64(&span, "mcp.response.size_bytes", response_size as i64);
        if let Some(error) = response.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or_default()
                .to_string();
            spans::set_attr_str(&span, "rpc.response.status_code", &code);
            spans::set_attr_str(&span, "error.type", &code);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error");
            record_error(&span, message);
        } else if let Some(result) = response.get("result") {
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                spans::set_attr_str(&span, "error.type", "tool_error");
                record_error(&span, &result_text(result));
            } else if let Some(structured) = result.get("structuredContent") {
                spans::set_output(&span, &summarize_output(structured));
            }
        }
    }
}

/// The exception event sets the span's error status; `error.message` keeps the message one
/// `JSONExtractString` away in SQL.
fn record_error(span: &tracing::Span, message: &str) {
    let message = truncate(message, MAX_TEXT_LEN);
    spans::set_attr_str(span, "error.message", message);
    spans::record_error(span, message.to_string());
}

/// The first client conversation ID, scoped by the caller so two callers never share one.
fn session_id(caller: &McpCaller, meta: &Map<String, Value>) -> Option<String> {
    let conversation = CONVERSATION_META_KEYS
        .iter()
        .find_map(|key| meta_id(meta.get(*key)))?;
    let caller = match caller {
        McpCaller::ApiKey(key) => format!("api_key:{}", key.id),
        McpCaller::User(user) => format!("user:{}", user.user_id),
    };
    Some(format!("{caller}:{conversation}"))
}

/// Client conversation, turn and call IDs as `mcp.meta.<key>` attributes.
fn client_meta_ids(meta: &Map<String, Value>) -> Vec<(String, String)> {
    let mut ids = Vec::new();
    for key in CONVERSATION_META_KEYS.iter().chain(ID_META_KEYS) {
        if let Some(id) = meta_id(meta.get(*key)) {
            ids.push((format!("mcp.meta.{key}"), id));
        }
    }
    for (key, fields) in NESTED_META_FIELDS {
        let Some(object) = meta.get(*key).and_then(meta_object) else {
            continue;
        };
        for field in *fields {
            let value = match object.get(*field) {
                Some(Value::String(text)) if !text.is_empty() => {
                    truncate(text, MAX_TEXT_LEN).to_string()
                }
                value => match meta_id(value) {
                    Some(id) => id,
                    None => continue,
                },
            };
            ids.push((format!("mcp.meta.{key}.{field}"), value));
        }
    }
    ids
}

/// An object, or a JSON string holding one.
fn meta_object(value: &Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(object) => Some(object.clone()),
        Value::String(text) => match serde_json::from_str(text).ok()? {
            Value::Object(object) => Some(object),
            _ => None,
        },
        _ => None,
    }
}

/// A non-empty string or number ID, cut to [`MAX_ID_LEN`].
fn meta_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(id) if !id.is_empty() => Some(truncate(id, MAX_ID_LEN).to_string()),
        Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

/// The person behind the call: the OAuth user, or the user who created the API key.
fn recorded_user_id(caller: &McpCaller) -> Option<Uuid> {
    match caller {
        McpCaller::ApiKey(key) => key.user_id,
        McpCaller::User(user) => Some(user.user_id),
    }
}

fn auth_kind(caller: &McpCaller) -> &'static str {
    match caller {
        McpCaller::ApiKey(_) => "api_key",
        McpCaller::User(_) => "oauth",
    }
}

fn header<'a>(req: &'a HttpRequest, name: &str) -> Option<&'a str> {
    req.headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty())
}

/// The arguments without credentials.
fn tool_input(arguments: Option<&Map<String, Value>>) -> Value {
    let mut input = arguments.cloned().unwrap_or_default();
    for field in SECRET_INPUT_FIELDS {
        input.remove(*field);
    }
    Value::Object(input)
}

/// What a result held, without its contents: each list's length and its records' names, and a
/// single record's id and name.
fn summarize_output(structured: &Value) -> Value {
    let Some(fields) = structured.as_object() else {
        return Value::Null;
    };
    let mut summary = Map::new();
    for (key, value) in fields {
        match value {
            Value::Array(items) if key == SQL_ROWS_FIELD => {
                summary.insert(key.clone(), json!({ "count": items.len() }));
            }
            Value::Array(items) => {
                let names: Vec<&str> = items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(Value::as_str))
                    .collect();
                let mut list = json!({ "count": items.len() });
                if !names.is_empty() {
                    list["names"] = json!(names);
                }
                summary.insert(key.clone(), list);
            }
            Value::String(_) | Value::Number(_) if matches!(key.as_str(), "id" | "name") => {
                summary.insert(key.clone(), value.clone());
            }
            _ => {}
        }
    }
    Value::Object(summary)
}

/// A failed tool result's text: the message we wrote for the model.
fn result_text(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn truncate(value: &str, max_len: usize) -> &str {
    let mut end = value.len().min(max_len);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::mcp_oauth::McpUser;

    fn meta(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn oauth_caller(user_id: Uuid) -> McpCaller {
        McpCaller::User(McpUser {
            user_id,
            client_id: "client".to_string(),
        })
    }

    #[test]
    fn session_ids_carry_the_client() {
        let id = issue_session_id(&Implementation::new("claude-code", "2.1.0"));
        assert!(id.bytes().all(|b| (0x21..=0x7e).contains(&b)), "{id}");
        let client = client_from_session_id(&id).unwrap();
        assert_eq!(client.name, "claude-code");
        assert_eq!(client.version, "2.1.0");
        assert_ne!(
            id,
            issue_session_id(&Implementation::new("claude-code", "2.1.0"))
        );
        assert!(client_from_session_id("3f2a9c1e-session").is_none());
    }

    #[test]
    fn sessions_come_from_client_conversation_ids_scoped_by_caller() {
        let user = Uuid::new_v4();
        let caller = oauth_caller(user);
        let cases = [
            (
                json!({ "threadId": "t-1", "vscode.conversationId": "c-1" }),
                "t-1",
            ),
            (
                json!({ "vscode.conversationId": "c-1", "vscode.requestId": "r-1" }),
                "c-1",
            ),
            (json!({ "openai/session": "o-1" }), "o-1"),
            (json!({ "com.anthropic/session": "a-1" }), "a-1"),
            (json!({ "gen_ai.conversation.id": 42 }), "42"),
            (
                json!({ "antigravity.google/root_conversation_id": "g-1" }),
                "g-1",
            ),
        ];
        for (meta_value, conversation) in cases {
            assert_eq!(
                session_id(&caller, &meta(meta_value)),
                Some(format!("user:{user}:{conversation}"))
            );
        }
        assert_ne!(
            session_id(
                &oauth_caller(Uuid::new_v4()),
                &meta(json!({ "threadId": "t-1" }))
            ),
            session_id(&caller, &meta(json!({ "threadId": "t-1" })))
        );
        // No client conversation ID, no session: turn and call IDs don't make one.
        let turn_only = json!({
            "vscode.requestId": "r-1",
            "traceparent": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            "io.modelcontextprotocol/aiInvocation": { "turnId": "turn-1" },
            "threadId": "",
        });
        assert_eq!(session_id(&caller, &meta(turn_only)), None);
    }

    #[test]
    fn client_ids_are_recorded_by_meta_key() {
        let ids = client_meta_ids(&meta(json!({
            "threadId": "t-1",
            "sessionId": "s-1",
            "callId": "call-1",
            "x-codex-turn-metadata": "{\"turn_id\":\"turn-1\",\"model\":\"m\",\"sandbox\":\"x\"}",
            "io.modelcontextprotocol/aiInvocation": { "turnId": 7, "userIntent": "find errors" },
            "other": "ignored",
        })));
        let expected = [
            ("mcp.meta.threadId", "t-1"),
            ("mcp.meta.sessionId", "s-1"),
            ("mcp.meta.callId", "call-1"),
            ("mcp.meta.x-codex-turn-metadata.turn_id", "turn-1"),
            ("mcp.meta.x-codex-turn-metadata.model", "m"),
            ("mcp.meta.io.modelcontextprotocol/aiInvocation.turnId", "7"),
            (
                "mcp.meta.io.modelcontextprotocol/aiInvocation.userIntent",
                "find errors",
            ),
        ];
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn inputs_drop_secrets() {
        let arguments = json!({
            "name": "p",
            "secrets": { "apiKey": "sk-123" },
            "context": "set up a profile",
        });
        let input = tool_input(arguments.as_object());
        assert_eq!(input, json!({ "name": "p", "context": "set up a profile" }));
        assert_eq!(tool_input(None), json!({}));
    }

    #[test]
    fn outputs_keep_names_and_counts_only() {
        let signals = json!({
            "signals": [
                { "id": "1", "name": "errors", "prompt": "find errors" },
                { "id": "2", "name": "loops", "prompt": "find loops" },
            ],
        });
        assert_eq!(
            summarize_output(&signals),
            json!({ "signals": { "count": 2, "names": ["errors", "loops"] } })
        );

        let rows = json!({ "rows": [{ "name": "customer span" }, { "name": "other" }] });
        assert_eq!(summarize_output(&rows), json!({ "rows": { "count": 2 } }));

        let profile = json!({ "id": "p1", "name": "prod", "models": ["m"], "config": {} });
        assert_eq!(
            summarize_output(&profile),
            json!({ "id": "p1", "name": "prod", "models": { "count": 1 } })
        );

        let schema = json!({ "schema": "<tables>...</tables>" });
        assert_eq!(summarize_output(&schema), json!({}));
    }

    #[test]
    fn failed_results_keep_their_message() {
        let result = json!({
            "content": [{ "type": "text", "text": "Pass `projectId`." }],
            "isError": true,
        });
        assert_eq!(result_text(&result), "Pass `projectId`.");
    }
}

//! A TOOL span per `/v1/mcp` tool call, sent to the internal project `MCP_INTERNAL_PROJECT_ID`.
//! Attributes follow the OTel GenAI MCP conventions, and calls are grouped into sessions and
//! turns by [`grouping`]. Result bodies are never stored: a span's output names records and
//! counts them, and an error keeps its message.

use std::sync::Arc;

use actix_web::{HttpMessage, HttpRequest, http::header::USER_AGENT};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rmcp::model::{ClientRequest, GetMeta, Implementation, JsonRpcRequest};
use serde_json::{Map, Value, json};
use tracing::info_span;
use uuid::Uuid;

use super::{
    AgentContext,
    grouping::{self, CallSignals, Grouping, TurnSource},
};
use crate::{
    auth::mcp_oauth::McpCaller,
    cache::Cache,
    instrumentation::{
        INTERNAL_TRACING_TARGET,
        spans::{self, InternalSpan, SpanContextCarrier, SpanType},
    },
};

pub(super) const MCP_SESSION_ID_HEADER: &str = "Mcp-Session-Id";
const MCP_PROTOCOL_VERSION_HEADER: &str = "MCP-Protocol-Version";
const TRACEPARENT_HEADER: &str = "traceparent";
/// Codex's per-call ID in `_meta`.
const META_CALL_ID: &str = "callId";
/// Client identity fields are cut to this length before they go into a session ID.
const MAX_CLIENT_FIELD_LEN: usize = 64;
/// Tool-input fields that are never stored (LLM profile credentials).
const SECRET_INPUT_FIELDS: &[&str] = &["secrets"];
/// `query_laminar_sql`'s result field: customer data, so only its length is recorded.
const SQL_ROWS_FIELD: &str = "rows";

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

/// The span of one tool call, open until [`ToolCallSpan::finish`].
pub(super) struct ToolCallSpan {
    span: tracing::Span,
    tool: String,
    cache: Arc<Cache>,
    project_id: Uuid,
    trace_id: Uuid,
    turn_source: TurnSource,
    quiet_turn_key: Option<String>,
}

/// Lets a tool record what it resolved on the call's span (request extension).
#[derive(Clone)]
pub(super) struct ToolSpanHandle(tracing::Span);

impl ToolSpanHandle {
    /// The project the call acted on, once access to it was checked.
    pub(super) fn record_project(&self, project_id: Uuid) {
        spans::set_metadata_str(&self.0, PROJECT_ID_METADATA, &project_id.to_string());
    }
}

const PROJECT_ID_METADATA: &str = "project_id";

impl ToolCallSpan {
    /// `None` for anything but `tools/call` or an unauthenticated request.
    pub(super) async fn start(
        project_id: Uuid,
        cache: Arc<Cache>,
        req: &HttpRequest,
        request: &JsonRpcRequest<ClientRequest>,
        agent_context: Option<&AgentContext>,
    ) -> Option<Self> {
        let ClientRequest::CallToolRequest(call) = &request.request else {
            return None;
        };
        let caller = req.extensions().get::<McpCaller>().cloned()?;
        let caller_id = caller_id(&caller);
        let meta = &request.request.get_meta().0.0;
        let mcp_session_id = header(req, MCP_SESSION_ID_HEADER);
        let client = request
            .request
            .get_meta()
            .client_info()
            .map(|info| ClientIdentity {
                name: info.name,
                version: info.version,
            })
            .or_else(|| mcp_session_id.and_then(client_from_session_id));
        let user_agent = header(req, USER_AGENT.as_str());

        let grouping = grouping::resolve(
            &cache,
            &CallSignals {
                caller: &caller_id,
                meta,
                traceparent: header(req, TRACEPARENT_HEADER),
                client_name: client.as_ref().map(|client| client.name.as_str()),
                user_agent,
            },
        )
        .await;

        let tool = call.params.name.as_ref();
        let span = info_span!(
            target: INTERNAL_TRACING_TARGET,
            parent: None,
            "mcp.tool_call",
            otel.name = %format!("tools/call {tool}"),
            otel.kind = "server",
        );
        let span = InternalSpan::wrap(span, SpanType::Tool)
            .project(Some(project_id))
            .join_trace(grouping.trace_id)
            .input(&tool_input(call.params.arguments.as_ref()))
            .metadata_str("grouping_source", &grouping.source())
            .metadata_str("auth", auth_kind(&caller));
        let span = match &grouping.session {
            Some(session) => span.session_id(&session.id),
            None => span,
        };
        let span = match recorded_user_id(&caller) {
            Some(user_id) => span.user_id(&user_id.to_string()),
            None => span,
        };
        let span = match &caller {
            McpCaller::ApiKey(key) => {
                span.metadata_str(PROJECT_ID_METADATA, &key.project_id.to_string())
            }
            McpCaller::User(user) => span.metadata_str("oauth_client_id", &user.client_id),
        };
        let span = match &client {
            Some(client) => span
                .metadata_str("client_name", &client.name)
                .metadata_str("client_version", &client.version),
            None => span,
        }
        .build();

        set_call_attributes(&span, &grouping, tool, &request.id.to_string());
        let protocol_version = request
            .request
            .get_meta()
            .protocol_version()
            .map(|version| version.to_string())
            .or_else(|| header(req, MCP_PROTOCOL_VERSION_HEADER).map(str::to_string));
        let optional = [
            ("mcp.protocol.version", protocol_version),
            (
                "mcp.client.name",
                client.as_ref().map(|client| client.name.clone()),
            ),
            (
                "mcp.client.version",
                client.as_ref().map(|client| client.version.clone()),
            ),
            ("user_agent.original", user_agent.map(str::to_string)),
            ("mcp.session.id", mcp_session_id.map(str::to_string)),
            (
                "mcp.context",
                agent_context.map(|context| context.0.clone()),
            ),
            (
                "gen_ai.tool.call.id",
                meta.get(META_CALL_ID)
                    .and_then(Value::as_str)
                    .map(str::to_string),
            ),
        ];
        for (key, value) in optional {
            if let Some(value) = value {
                spans::set_attr_str(&span, key, &value);
            }
        }

        Some(Self {
            span,
            tool: tool.to_string(),
            cache,
            project_id,
            trace_id: grouping.trace_id,
            turn_source: grouping.turn_source,
            quiet_turn_key: grouping.quiet_turn_key,
        })
    }

    pub(super) fn handle(&self) -> ToolSpanHandle {
        ToolSpanHandle(self.span.clone())
    }

    /// Record how the call ended from the serialized JSON-RPC response, and end the span.
    pub(super) fn finish(self, response: &Value) {
        if let Some(error) = response.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_i64)
                .unwrap_or_default();
            spans::set_attr_i64(&self.span, "rpc.response.status_code", code);
            spans::set_attr_str(&self.span, "error.type", &code.to_string());
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("JSON-RPC error");
            spans::record_error(&self.span, message.to_string());
        } else if let Some(result) = response.get("result") {
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                spans::set_attr_str(&self.span, "error.type", "tool_error");
                spans::record_error(&self.span, result_text(result));
            } else if let Some(structured) = result.get("structuredContent") {
                spans::set_output(&self.span, &summarize_output(structured));
            }
        }
        // Read before the span ends below, so the turn end can name it as its parent.
        let last_call = SpanContextCarrier::from_span(&self.span);
        let Self {
            tool,
            cache,
            project_id,
            trace_id,
            turn_source,
            quiet_turn_key,
            ..
        } = self;
        tokio::spawn(async move {
            // The quiet gap runs from the end of the last call, so a long call doesn't split its
            // turn.
            if let Some(key) = quiet_turn_key {
                grouping::end_quiet_turn_call(&cache, &key, trace_id).await;
            }
            let call = Uuid::new_v4();
            grouping::record_last_call(&cache, trace_id, call).await;
            tokio::time::sleep(grouping::turn_end_wait(turn_source)).await;
            if let Some(last_call) = last_call
                && grouping::is_last_call(&cache, trace_id, call).await
            {
                emit_turn_end(project_id, last_call, &tool);
            }
        });
    }
}

/// Close a turn once it has gone quiet. Signals trigger on this span's name, so they run once per
/// turn with every call already in the trace. It is a child of the turn's last call, not a root:
/// `traces_static` keeps the last root written, so a root here would rename every turn's trace.
fn emit_turn_end(project_id: Uuid, last_call: SpanContextCarrier, last_tool: &str) {
    let span = info_span!(target: INTERNAL_TRACING_TARGET, parent: None, "mcp.turn_end");
    InternalSpan::wrap(span, SpanType::Default)
        .project(Some(project_id))
        .parent(Some(last_call))
        .span_path_root(last_tool)
        .build();
}

fn set_call_attributes(span: &tracing::Span, grouping: &Grouping, tool: &str, request_id: &str) {
    spans::set_attr_str(span, "mcp.method.name", "tools/call");
    spans::set_attr_str(span, "gen_ai.operation.name", "execute_tool");
    spans::set_attr_str(span, "gen_ai.tool.name", tool);
    spans::set_attr_str(span, "jsonrpc.request.id", request_id);
    if let Some(session) = &grouping.session {
        spans::set_attr_str(span, "mcp.grouping.session_key", &session.key);
        spans::set_attr_str(span, "mcp.grouping.session_source", session.source.as_str());
    }
    spans::set_attr_str(
        span,
        "mcp.grouping.turn_source",
        grouping.turn_source.as_str(),
    );
}

/// Every session is scoped by this, so two callers never share one. Never recorded.
fn caller_id(caller: &McpCaller) -> String {
    match caller {
        McpCaller::ApiKey(key) => format!("api_key:{}", key.id),
        McpCaller::User(user) => format!("user:{}", user.user_id),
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

fn truncate(value: &str, max_len: usize) -> &str {
    let mut end = value.len().min(max_len);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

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

//! Span search tools: full-text search over span content, backed by Quickwit.

use rmcp::{
    ErrorData as McpError, RoleServer,
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::CallToolResponse,
    schemars,
    service::RequestContext,
    tool, tool_router,
};
use serde::Serialize;

use super::{LaminarMcpServer, ProjectParam, ProjectScope, ToolError, ToolOutput};

const SEARCH_DEFAULT_HITS: usize = 50;
const SEARCH_MAX_HITS: usize = 200;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SearchSpansParams {
    /// Text to find in span inputs, outputs and attributes, matched as a phrase.
    pub query: String,
    /// Maximum number of spans to return (default 50, max 200).
    #[serde(default)]
    #[schemars(range(min = 1, max = 200))]
    pub limit: Option<usize>,
    #[serde(flatten)]
    pub project: ProjectParam,
}

#[derive(Serialize, schemars::JsonSchema)]
struct SpanHits {
    spans: Vec<SpanHit>,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct SpanHit {
    trace_id: String,
    span_id: String,
}

#[tool_router(router = span_tools, vis = "pub(super)")]
impl LaminarMcpServer {
    /// Full-text search over span inputs, outputs and attributes from the last 7 days. Use it to
    /// find spans by content (an error message, a user request, a tool argument) that SQL cannot
    /// match efficiently. Returns `spans` as `{ traceId, spanId }`; load their details with
    /// `query_laminar_sql`.
    #[tool(
        name = "search_spans",
        title = "Search spans",
        output_schema = schema_for_output::<SpanHits>(),
        annotations(
            title = "Search spans",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn search_spans(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(params): Parameters<SearchSpansParams>,
    ) -> Result<CallToolResponse, McpError> {
        // Unaudited, like the `spans/search` route.
        self.run(
            "search_spans",
            &context,
            params.project.project_id,
            None,
            |scope: ProjectScope| async move {
                let query = params.query.trim();
                if query.is_empty() {
                    return Ok(ToolOutput::json(&SpanHits { spans: vec![] }));
                }
                let quickwit = self.quickwit.as_ref().ok_or_else(|| {
                    ToolError::message(
                        "Full-text search is not enabled on this Laminar deployment. \
                         Use `query_laminar_sql` instead.",
                    )
                })?;
                let limit = params
                    .limit
                    .filter(|l| *l > 0)
                    .unwrap_or(SEARCH_DEFAULT_HITS)
                    .min(SEARCH_MAX_HITS);
                // No snippets: they are cut from raw rows and would bypass PII masking.
                let hits = crate::search::search_spans(
                    quickwit,
                    &self.clickhouse,
                    scope.project_id,
                    query,
                    None,
                    limit,
                    0,
                    None,
                    None,
                    false,
                )
                .await
                .map_err(|e| ToolError::Internal(anyhow::anyhow!("{e}")))?;
                let spans = hits
                    .into_iter()
                    .map(|hit| SpanHit {
                        trace_id: hit.trace_id,
                        span_id: hit.span_id,
                    })
                    .collect();
                Ok(ToolOutput::json(&SpanHits { spans }))
            },
        )
        .await
    }
}

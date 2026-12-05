//! Trace write tools: the MCP twin of `lmnr-cli trace tag add`.

use rmcp::{
    ErrorData as McpError, RoleServer,
    handler::server::{tool::schema_for_output, wrapper::Parameters},
    model::CallToolResponse,
    schemars,
    service::RequestContext,
    tool, tool_router,
};
use serde::Serialize;
use uuid::Uuid;

use super::{
    LaminarMcpServer, ProjectParam, ProjectScope, TRACE_ID_PATTERN, ToolError, ToolOutput,
};
use crate::ch::trace_tags::add_trace_tags;

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AddTraceTagsParams {
    /// The trace to tag, as `traces.id` or `spans.trace_id` from `query_laminar_sql`.
    #[schemars(with = "String", regex(pattern = TRACE_ID_PATTERN))]
    pub trace_id: Uuid,
    /// Labels to attach, e.g. `reviewed` or `bad-tool-call`; find the trace by them later in
    /// `traces.trace_tags`.
    #[schemars(length(min = 1))]
    pub tags: Vec<String>,
    #[serde(flatten)]
    pub project: ProjectParam,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
struct TaggedTrace {
    #[schemars(with = "String")]
    trace_id: Uuid,
    /// The tags this call added, trimmed.
    tags: Vec<String>,
}

#[tool_router(router = trace_tools, vis = "pub(super)")]
impl LaminarMcpServer {
    /// Add tags to a trace, e.g. to mark traces you reviewed. Existing tags are kept, and adding
    /// a tag the trace already has changes nothing. Tags are queryable with `query_laminar_sql`
    /// (`traces.trace_tags`). Returns the trace id and the tags added.
    #[tool(
        name = "add_trace_tags",
        title = "Add trace tags",
        output_schema = schema_for_output::<TaggedTrace>(),
        annotations(
            title = "Add trace tags",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn add_trace_tags(
        &self,
        context: RequestContext<RoleServer>,
        Parameters(params): Parameters<AddTraceTagsParams>,
    ) -> Result<CallToolResponse, McpError> {
        // Unaudited, like `/v1/tag` and UI tagging.
        self.run(
            "add_trace_tags",
            &context,
            params.project.project_id,
            None,
            |scope: ProjectScope| async move {
                let tags: Vec<String> = params
                    .tags
                    .into_iter()
                    .map(|tag| tag.trim().to_string())
                    .filter(|tag| !tag.is_empty())
                    .collect();
                if tags.is_empty() {
                    return Err(ToolError::message("No tags provided"));
                }
                add_trace_tags(
                    self.clickhouse.clone(),
                    scope.project_id,
                    params.trace_id,
                    tags.clone(),
                )
                .await?;
                Ok(ToolOutput::json(&TaggedTrace {
                    trace_id: params.trace_id,
                    tags,
                }))
            },
        )
        .await
    }
}

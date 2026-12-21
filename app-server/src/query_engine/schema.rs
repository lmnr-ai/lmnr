//! Static SQL schema, the single source of truth surfaced to BOTH the Platform Agent (its prompt's
//! table index and `describe_tables` tool) and the MCP `get_sql_schema` tool
//! (`api::v1::mcp`).
//! Lives here next to the validator allowlist (`validator::TableRegistry`) it must mirror — drift
//! between this list, the validator, and frontend `sql/utils.ts` (`tableSchemas`/`enumValues`) breaks
//! generation. The caller writes LOGICAL table names; the query engine rewrites them to
//! project-scoped view functions and injects `project_id` (plus the access
//! policy for `spans` / `traces`).

#[derive(serde::Serialize)]
pub struct Column {
    pub name: &'static str,
    #[serde(rename = "type")]
    pub ty: &'static str,
    pub description: &'static str,
}

#[derive(serde::Serialize)]
pub struct Table {
    pub name: &'static str,
    pub description: &'static str,
    pub columns: &'static [Column],
}

/// A constrained column and the literals it accepts.
#[derive(serde::Serialize)]
pub struct EnumDef {
    pub name: &'static str,
    pub values: &'static [&'static str],
}

/// Wire shape of `GET /v1/sql/schema` (and its `/v1/cli` twin). Serialized
/// straight from the `TABLES` / `ENUMS` consts below, so the endpoint, the MCP
/// `get_sql_schema` tool, and the agent prompt cannot disagree.
#[derive(serde::Serialize)]
pub struct SqlSchema {
    pub tables: &'static [Table],
    pub enums: Vec<EnumDef>,
}

const fn col(name: &'static str, ty: &'static str, description: &'static str) -> Column {
    Column {
        name,
        ty,
        description,
    }
}

/// Constrained columns and their allowed literals (mirrors `enumValues`); stops the model inventing values.
const ENUMS: &[(&str, &[&str])] = &[
    (
        "span_type",
        &[
            "DEFAULT",
            "LLM",
            "EXECUTOR",
            "EVALUATOR",
            "EVALUATION",
            "TOOL",
            "HUMAN_EVALUATOR",
            "CACHED",
            "UNKNOWN",
        ],
    ),
    ("trace_type", &["DEFAULT", "EVALUATION", "PLAYGROUND"]),
    ("status", &["success", "error"]),
    (
        "signal_run_status",
        &["PENDING", "PROCESSING", "COMPLETED", "FAILED", "UNKNOWN"],
    ),
    ("signal_run_mode", &["BATCH", "REALTIME", "UNKNOWN"]),
];

/// Every column holding a big stringified payload ends its description with the same sentence:
/// "— LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped". The agent picks
/// its SELECT list while reading these lines, so the warning has to sit here and not only in the
/// tool doc: annotating them cut raw payload selects from 146 to 18 of 323 replayed production
/// turns, and lifted the compile rate from 0.920 to 0.972. The sentence is written out at each
/// column rather than factored into a helper, so a reader of any one line sees what the agent sees;
/// `payload_columns_carry_the_large_warning` below fails if a column stops carrying it.
const TABLES: &[Table] = &[
    Table {
        name: "spans",
        description: "Individual spans within traces: timing, tokens, costs, and LLM-specific data.",
        columns: &[
            col("span_id", "UUID", "Unique id of the span"),
            col("trace_id", "UUID", "Id of the trace this span belongs to"),
            col("parent_span_id", "UUID", "Id of the parent span"),
            col("name", "String", "Name of the span"),
            col("path", "String", "Hierarchical path, e.g. 'outer.inner'"),
            col(
                "span_type",
                "String (enum span_type)",
                "Span type, e.g. 'LLM', 'TOOL', 'DEFAULT'",
            ),
            col("status", "String (enum status)", "'success' or 'error'"),
            col("start_time", "DateTime64(9,'UTC')", "When the span started"),
            col("end_time", "DateTime64(9,'UTC')", "When the span ended"),
            col("duration", "Decimal(18,9)", "Duration in seconds"),
            col(
                "input",
                "String",
                "Span input as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "output",
                "String",
                "Span output as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "input_preview",
                "String",
                "Same as input, except that a large input of a non-LLM span is a truncated JSON preview; cheap to read across many spans — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "output_preview",
                "String",
                "Same as output, except that a large output of a non-LLM span is a truncated JSON preview; cheap to read across many spans — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col("request_model", "String", "LLM model requested"),
            col("response_model", "String", "LLM model in the response"),
            col("model", "String", "coalesce(request_model, response_model)"),
            col(
                "provider",
                "String",
                "LLM provider, e.g. 'openai', 'anthropic'",
            ),
            col("input_tokens", "Int64", "Input tokens"),
            col("output_tokens", "Int64", "Output tokens"),
            col("total_tokens", "Int64", "Total tokens"),
            col(
                "cache_read_input_tokens",
                "UInt64",
                "Tokens read from prompt cache",
            ),
            col(
                "cache_creation_input_tokens",
                "UInt64",
                "Tokens written to prompt cache",
            ),
            col("reasoning_tokens", "UInt64", "Reasoning tokens"),
            col("input_cost", "Float64", "Input cost"),
            col("output_cost", "Float64", "Output cost"),
            col("total_cost", "Float64", "Total cost"),
            col(
                "attributes",
                "String",
                "Span attributes as stringified JSON: Laminar's own lmnr.* keys plus any custom \
                 attributes the app set on the span, as top-level keys. List the keys present with \
                 SELECT arrayJoin(JSONExtractKeys(attributes)) AS key, count() AS n FROM spans \
                 WHERE <time filter> GROUP BY key ORDER BY n DESC; read one with \
                 JSONExtractString(attributes, '<key>') — LARGE: select as substring(col, 1, 2000), \
                 never raw, or the row is dropped",
            ),
            col("tags", "Array(String)", "Span-level tags"),
            col(
                "tool_definitions",
                "String",
                "Tool definitions exposed to the LLM span as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "events",
                "Array(Tuple(timestamp Int64, name String, attributes String))",
                "Span events; timestamp is unix nanoseconds, attributes is stringified JSON",
            ),
        ],
    },
    Table {
        name: "traces",
        description: "Top-level trace records aggregating span data with session and user context. \
               Filter on start_time/end_time to bound the scan.",
        columns: &[
            col("id", "UUID", "Unique id of the trace"),
            col(
                "trace_type",
                "String (enum trace_type)",
                "'DEFAULT', 'EVALUATION', or 'PLAYGROUND'",
            ),
            col(
                "metadata",
                "String",
                "Trace metadata as stringified JSON: custom keys the app set on the trace. List the \
                 keys present with SELECT arrayJoin(JSONExtractKeys(metadata)) AS key, count() AS n \
                 FROM traces WHERE <time filter> GROUP BY key ORDER BY n DESC — LARGE: select as \
                 substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "start_time",
                "DateTime64(9,'UTC')",
                "When the trace started",
            ),
            col("end_time", "DateTime64(9,'UTC')", "When the trace ended"),
            col("duration", "Float64", "Duration in seconds"),
            col("input_tokens", "Int64", "Input tokens"),
            col("output_tokens", "Int64", "Output tokens"),
            col("total_tokens", "Int64", "Total tokens"),
            col(
                "cache_read_input_tokens",
                "UInt64",
                "Tokens read from prompt cache",
            ),
            col(
                "cache_creation_input_tokens",
                "UInt64",
                "Tokens written to prompt cache",
            ),
            col("reasoning_tokens", "UInt64", "Reasoning tokens"),
            col("input_cost", "Float64", "Input cost"),
            col("output_cost", "Float64", "Output cost"),
            col("total_cost", "Float64", "Total cost"),
            col(
                "status",
                "String (enum status)",
                "'error' if any span errored, else 'success'",
            ),
            col("user_id", "String", "User id sent with the trace"),
            col("session_id", "String", "Session identifier"),
            col("top_span_id", "UUID", "Id of the top-level span"),
            col("top_span_name", "String", "Name of the top-level span"),
            col(
                "top_span_type",
                "String (enum span_type)",
                "Type of the top-level span",
            ),
            col(
                "tags",
                "Array(String)",
                "Union of span-level tags in the trace",
            ),
            col(
                "trace_tags",
                "Array(String)",
                "Tags applied directly to the trace",
            ),
            col(
                "span_names",
                "Array(String)",
                "De-duplicated span names in the trace",
            ),
            col(
                "agent_input",
                "String",
                "Extracted agent task / user input for the trace (stringified JSON / raw string) — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "has_browser_session",
                "Bool",
                "Whether the trace has a recorded browser session",
            ),
            col(
                "signal_events",
                "Array(Tuple(event_id UUID, signal_id UUID, severity UInt8, payload String, timestamp DateTime64(9, 'UTC'), updated_at DateTime64(9, 'UTC')))",
                "Signal events that fired on this trace, read from signal_events when the query runs, so discarded events and those of deleted signals are excluded. ARRAY JOIN signal_events AS e to unnest, then read e.payload. Reading this column scans the project's signal events created since the query's earliest start_time, so narrow by time first. e.timestamp is when the event fired, e.updated_at when it last changed; signal names live in the signals table, join on signal_id. e.payload is the full event JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "clusters",
                "Array(Tuple(id UUID, signal_id UUID, name String, level UInt8, parent_id UUID, num_signal_events UInt32, created_at DateTime64(9), updated_at DateTime64(9)))",
                "Named clusters (L1 and ancestors) this trace's signal events belong to. Empty until events are clustered. Prefer this over joining signal_events to clusters. Ancestors are already included as their own elements; walk between them with parent_id. num_signal_events counts the whole cluster, not this trace",
            ),
            col(
                "agent_versions",
                "Array(Tuple(agent_hash String, version_hash String, model String))",
                "Agent versions that ran in this trace, one element per (agent, version, model) seen; model is '' when unknown. ARRAY JOIN agent_versions AS v to compare error rates or signal events across versions and models, counting traces with uniqExact(id), not count(), since a trace repeats once per model. Join the agent_versions table on version_hash for version numbers and shown_version_hash (deleted versions). Beta: shape may change. Traces are not tagged instantly, so recent traces may be empty",
            ),
            col(
                "release",
                "String",
                "Release of the code that produced the trace, as sent by the SDK (usually the short git SHA, 7 lowercase hex chars). Empty when the SDK sent none",
            ),
        ],
    },
    Table {
        name: "trace_outputs",
        description: "Extracted final agent output per trace: the output-message array of the \
               last LLM call on the trace's main-agent path.",
        columns: &[
            col("trace_id", "UUID", "Id of the trace"),
            col(
                "start_time",
                "DateTime64(9,'UTC')",
                "Start time of the trace this output belongs to",
            ),
            col(
                "agent_output",
                "Array(String)",
                "Output messages of the trace's final LLM call, one stringified JSON message per element",
            ),
        ],
    },
    Table {
        name: "trajectories",
        description: "The LLM conversation of each trace, for export: every message the trace's \
               LLM calls sent or produced, once each, in the order the model first saw them, \
               including history the calls replayed. Messages are stored as the \
               instrumentation sent them (provider format). Always filter by trace_id \
               (`=` or `IN (SELECT id FROM traces WHERE ...)`): a start_time range alone reads \
               every LLM span of the project. Do not join it to traces for listing.",
        columns: &[
            col("trace_id", "UUID", "Id of the trace"),
            col(
                "start_time",
                "DateTime64(9,'UTC')",
                "Start time of the trace's first LLM call",
            ),
            col(
                "trajectory",
                "String",
                "JSON array of the trace's messages, each {span_id, is_output, position, role, message}: \
                 span_id is the LLM span the message first appeared in, is_output whether it was that \
                 span's output, position its index in the span's input or output, role one of system, \
                 user, assistant, tool, tool_definitions, other, and message the message as sent. \
                 Assistant turns resent as history are left out",
            ),
        ],
    },
    Table {
        name: "trajectory_messages",
        description: "The same messages as trajectories, one row per message, for reading part of a \
               conversation. Order a trace's messages by message_index. Filtering on role \
               (`role = ...` or `role IN (...)`) also skips reading the other messages' content, \
               so use it to leave out large tool results. Always filter by trace_id \
               (`=` or `IN (SELECT id FROM traces WHERE ...)`).",
        columns: &[
            col("trace_id", "UUID", "Id of the trace"),
            col(
                "start_time",
                "DateTime64(9,'UTC')",
                "Start time of the trace's first LLM call",
            ),
            col(
                "message_index",
                "UInt32",
                "Order of the message in the trace's conversation (gaps where resent assistant turns were left out)",
            ),
            col(
                "span_id",
                "UUID",
                "The LLM span the message first appeared in",
            ),
            col(
                "is_output",
                "Bool",
                "Whether the message was that span's output",
            ),
            col(
                "position",
                "UInt32",
                "Index of the message in the span's input or output",
            ),
            col(
                "role",
                "String",
                "One of system, user, assistant, tool, tool_definitions, other",
            ),
            col(
                "message",
                "String",
                "The message as the instrumentation sent it (JSON)",
            ),
        ],
    },
    Table {
        name: "evaluation_trials",
        description: "Results from evaluations, one row per trial: scores, executor output, and denormalized trace data. \
               `evaluation_datapoints` is an alias for this table.",
        columns: &[
            col("id", "UUID", "Unique id of the evaluation datapoint"),
            col("evaluation_id", "UUID", "Id of the evaluation"),
            col("evaluation_name", "String", "Name of the evaluation"),
            col("trace_id", "UUID", "Id of the associated trace"),
            col(
                "created_at",
                "DateTime64(9,'UTC')",
                "When the Trial was first saved",
            ),
            col(
                "data",
                "String",
                "Input data — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "target",
                "String",
                "Target / expected output — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "metadata",
                "String",
                "Metadata as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "executor_output",
                "String",
                "Executor output — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col("index", "UInt64", "Index within the evaluation"),
            col(
                "task_id",
                "String",
                "Task (test case) id; rows sharing a task_id within an evaluation are repeated trials of one task",
            ),
            col(
                "task_version_hash",
                "String",
                "Content hash of the eval dataset task version the trial ran ('' if unknown); the task's name is metadata.dataset_task",
            ),
            col("group_id", "String", "Group id of the evaluation run"),
            col(
                "scores",
                "String",
                "Stringified JSON object: score name -> value — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col("dataset_id", "UUID", "Linked dataset id (nil if none)"),
            col(
                "dataset_datapoint_id",
                "UUID",
                "Linked dataset datapoint id (nil if none)",
            ),
            col(
                "dataset_datapoint_created_at",
                "DateTime64(9,'UTC')",
                "When the linked dataset datapoint was created (unix epoch if none)",
            ),
            col(
                "updated_at",
                "DateTime64(9,'UTC')",
                "When the Trial was last updated",
            ),
            // Everything below is denormalized from the associated trace; all
            // are nil/empty/zero when the datapoint has no trace.
            col(
                "duration",
                "Decimal(18,9)",
                "Duration in seconds from the associated trace",
            ),
            col(
                "start_time",
                "DateTime64(9,'UTC')",
                "Start time of the associated trace",
            ),
            col(
                "end_time",
                "DateTime64(9,'UTC')",
                "End time of the associated trace",
            ),
            col("input_cost", "Float64", "Input cost from the trace"),
            col("output_cost", "Float64", "Output cost from the trace"),
            col(
                "total_cost",
                "Float64",
                "Total cost from the associated trace",
            ),
            col("input_tokens", "Int64", "Input tokens from the trace"),
            col("output_tokens", "Int64", "Output tokens from the trace"),
            col(
                "total_tokens",
                "Int64",
                "Total tokens from the associated trace",
            ),
            col(
                "trace_status",
                "LowCardinality(String) (enum status)",
                "Status of the associated trace",
            ),
            col(
                "trace_metadata",
                "String",
                "Metadata of the associated trace as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "trace_tags",
                "Array(String)",
                "Tags of the associated trace",
            ),
            col(
                "top_span_id",
                "UUID",
                "Id of the top-level span of the associated trace",
            ),
            col(
                "trace_spans",
                "Array(Tuple(name String, duration Float64, type String))",
                "Spans of the associated trace; `type` is the numeric span type as a string",
            ),
        ],
    },
    Table {
        name: "dataset_datapoints",
        description: "Data points in datasets with input data, targets, and metadata.",
        columns: &[
            col("id", "UUID", "Unique id"),
            col("created_at", "DateTime64(9,'UTC')", "When created"),
            col("dataset_id", "UUID", "Id of the dataset"),
            col("dataset_name", "String", "Name of the dataset"),
            col(
                "data",
                "String",
                "Input data — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "target",
                "String",
                "Target / expected output — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "metadata",
                "String",
                "Additional metadata — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "task_id",
                "String",
                "Task id evaluations group trials by; unique within the dataset",
            ),
        ],
    },
    Table {
        name: "dataset_datapoint_versions",
        description: "Same columns as dataset_datapoints, but every version of each datapoint \
               rather than only the latest.",
        columns: &[
            col("id", "UUID", "Unique id"),
            col("created_at", "DateTime64(9,'UTC')", "When created"),
            col("dataset_id", "UUID", "Id of the dataset"),
            col("dataset_name", "String", "Name of the dataset"),
            col(
                "data",
                "String",
                "Input data — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "target",
                "String",
                "Target / expected output — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "metadata",
                "String",
                "Additional metadata — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "task_id",
                "String",
                "Task id evaluations group trials by; unique within the dataset",
            ),
        ],
    },
    Table {
        name: "logs",
        description: "Log entries with severity, body, and trace correlation.",
        columns: &[
            col("log_id", "UUID", "Unique id of the log"),
            col("time", "DateTime64(9,'UTC')", "When the log occurred"),
            col(
                "observed_time",
                "DateTime64(9,'UTC')",
                "When the log was observed",
            ),
            col("severity_number", "UInt8", "Numeric severity"),
            col("severity_text", "String", "Severity text"),
            col(
                "body",
                "String",
                "Log body — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "attributes",
                "String",
                "Attributes as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col("trace_id", "UUID", "Id of the trace"),
            col("span_id", "UUID", "Id of the span"),
            col("flags", "UInt32", "Flags for the log"),
            col("event_name", "String", "Event name"),
        ],
    },
    Table {
        name: "signal_runs",
        description: "Execution records for signals with status and error info.",
        columns: &[
            col("signal_id", "UUID", "Id of the signal"),
            col("job_id", "UUID", "Id of the job"),
            col("trigger_id", "UUID", "Id of the trigger"),
            col("run_id", "UUID", "Id of the run"),
            col("trace_id", "UUID", "Id of the trace"),
            col(
                "status",
                "String (enum signal_run_status)",
                "Pipeline stage: 'PENDING' (elected, waiting on the agent), 'PROCESSING' (agent running), 'COMPLETED', 'FAILED'",
            ),
            col(
                "mode",
                "String (enum signal_run_mode)",
                "Legacy: 'REALTIME' on every new run, 'BATCH' only on older rows. Backfill runs are the ones with a non-nil job_id",
            ),
            col("event_id", "UUID", "Id of the produced event"),
            col("error_message", "String", "Error message if the run failed"),
            col("updated_at", "DateTime64(9,'UTC')", "When last updated"),
            col(
                "input_tokens",
                "UInt32",
                "Input tokens spent evaluating the signal",
            ),
            col(
                "cache_read_tokens",
                "UInt32",
                "Cached input tokens read (a subset of input_tokens)",
            ),
            col(
                "output_tokens",
                "UInt32",
                "Output tokens produced by the signal agent",
            ),
            col(
                "signal_version",
                "UInt32",
                "Signal definition version the run used; 0 predates versioning",
            ),
        ],
    },
    Table {
        name: "signal_events",
        description: "Events emitted by signals during execution. Excludes L0 clusters in `clusters`.",
        columns: &[
            col("id", "UUID", "Unique id of the signal event"),
            col("signal_id", "UUID", "Id of the signal"),
            col("signal_name", "String", "Current name of the signal"),
            col("trace_id", "UUID", "Id of the trace"),
            col("run_id", "UUID", "Id of the run"),
            col(
                "name",
                "String",
                "Alias of signal_name, kept for older queries; use signal_name",
            ),
            col(
                "payload",
                "String",
                "Payload as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "timestamp",
                "DateTime64(9,'UTC')",
                "When the event occurred",
            ),
            col("severity", "UInt8", "0 = INFO, 1 = WARNING, 2 = CRITICAL"),
            col(
                "clusters",
                "Array(UUID)",
                "Cluster ids this event belongs to (excludes L0)",
            ),
            col(
                "leaf_clusters",
                "Array(UUID)",
                "L1 (finest named) cluster ids this event belongs to",
            ),
            col(
                "cluster_details",
                "Array(Tuple(id UUID, name String, level UInt8))",
                "Named clusters this event belongs to, with name and level (excludes L0)",
            ),
            col(
                "signal_version",
                "UInt32",
                "Signal definition version that produced the event; 0 predates versioning",
            ),
        ],
    },
    Table {
        name: "clusters",
        description: "Hierarchy of clusters of similar signal events. Excludes L0 clusters. Use this when \
               the user asks about clusters / clustering / grouped signal events.",
        columns: &[
            col("id", "UUID", "Unique id of the cluster"),
            col(
                "signal_id",
                "UUID",
                "Id of the signal the cluster belongs to",
            ),
            col("name", "String", "Human-readable cluster name"),
            col("level", "UInt8", "Level in the hierarchy; higher = coarser"),
            col(
                "parent_id",
                "UUID",
                "Parent cluster id (nil UUID for top-level)",
            ),
            col(
                "num_signal_events",
                "UInt32",
                "Number of clustered event summaries in the cluster (an event contributes once per summary)",
            ),
            col(
                "num_children_clusters",
                "UInt16",
                "Number of immediate child clusters",
            ),
            col("created_at", "DateTime64(9,'UTC')", "When created"),
            col("updated_at", "DateTime64(9,'UTC')", "When last updated"),
        ],
    },
    Table {
        name: "signals",
        description: "Signal definitions stored in Postgres: prompt, output schema, model, and current version. Join to signal_events / signal_runs / traces.signal_events on signals.id = signal_id; for just the name, use signal_events.signal_name.",
        columns: &[
            col("id", "UUID", "Unique id of the signal"),
            col("name", "String", "Signal name, unique per project"),
            col("prompt", "String", "Signal definition prompt"),
            col(
                "structured_output_schema",
                "String",
                "JSON schema the signal's output conforms to",
            ),
            col("metadata", "String", "Signal metadata, as a JSON object"),
            col(
                "llm_model",
                "Nullable(String)",
                "Model the signal runs on; NULL when it uses the deployment default",
            ),
            col("created_at", "DateTime64(6)", "When the signal was created"),
            col("version", "Int32", "Current definition version"),
        ],
    },
    Table {
        name: "evaluations",
        description: "Evaluations stored in Postgres: name, group and metadata. Join to evaluation_trials on evaluations.id = evaluation_id; for just the name, use evaluation_trials.evaluation_name.",
        columns: &[
            col("id", "UUID", "Unique id of the evaluation"),
            col("name", "String", "Evaluation name"),
            col("group_id", "String", "Group the evaluation belongs to"),
            col(
                "metadata",
                "Nullable(String)",
                "Evaluation metadata, as a JSON object",
            ),
            col(
                "created_at",
                "DateTime64(6)",
                "When the evaluation was created",
            ),
        ],
    },
    Table {
        name: "datasets",
        description: "Datasets stored in Postgres. Join to dataset_datapoints on datasets.id = dataset_id; for just the name, use dataset_datapoints.dataset_name.",
        columns: &[
            col("id", "UUID", "Unique id of the dataset"),
            col("name", "String", "Dataset name"),
            col(
                "indexed_on",
                "Nullable(String)",
                "Legacy indexing setting, unused by Laminar; usually NULL",
            ),
            col(
                "created_at",
                "DateTime64(6)",
                "When the dataset was created",
            ),
        ],
    },
    Table {
        name: "dashboards",
        description: "Project dashboards stored in Postgres. Join to dashboard_charts on dashboards.id = dashboard_id.",
        columns: &[
            col("id", "UUID", "Unique id of the dashboard"),
            col("name", "String", "Dashboard name"),
            col(
                "created_at",
                "DateTime64(6)",
                "When the dashboard was created",
            ),
        ],
    },
    Table {
        name: "dashboard_charts",
        description: "Charts on project dashboards, stored in Postgres. The grid is 12 columns wide; a chart's position is settings.layout {x, y, w, h} in grid units.",
        columns: &[
            col("id", "UUID", "Unique id of the chart"),
            col(
                "dashboard_id",
                "UUID",
                "Id of the dashboard the chart is on",
            ),
            col("name", "String", "Chart title"),
            col(
                "query",
                "String",
                "SQL the chart runs, with {start_time:DateTime64} / {end_time:DateTime64} / {interval_unit:String} parameters",
            ),
            col(
                "settings",
                "String",
                "Chart settings as a JSON object: {config, layout, queryStructure}. Read fields with JSONExtract, e.g. JSONExtractInt(settings, 'layout', 'y')",
            ),
            col("created_at", "DateTime64(6)", "When the chart was created"),
        ],
    },
    Table {
        name: "alerts",
        description: "Signal alerts stored in Postgres. Join to alert_targets and alert_filters on alerts.id = alert_id, and to signals on alerts.signal_id = signals.id.",
        columns: &[
            col("id", "UUID", "Unique id of the alert"),
            col("name", "String", "Alert name"),
            col(
                "type",
                "String",
                "SIGNAL_EVENT (notify on each matching signal event) or NEW_CLUSTER (notify when a new cluster forms)",
            ),
            col("signal_id", "UUID", "Id of the signal the alert watches"),
            col(
                "metadata",
                "String",
                "Alert settings as a JSON object: severities (levels 0 info, 1 warning, 2 critical; absent means [2]), skipSimilar and disabled (true when set, absent otherwise)",
            ),
            col("created_at", "DateTime64(6)", "When the alert was created"),
        ],
    },
    Table {
        name: "alert_targets",
        description: "Where alerts are delivered, stored in Postgres: one row per Slack channel or subscribed member email.",
        columns: &[
            col("id", "UUID", "Unique id of the target"),
            col("alert_id", "UUID", "Id of the alert"),
            col("type", "String", "SLACK or EMAIL"),
            col(
                "channel_id",
                "Nullable(String)",
                "Slack channel id; NULL for EMAIL targets",
            ),
            col(
                "channel_name",
                "Nullable(String)",
                "Slack channel name; NULL for EMAIL targets",
            ),
            col(
                "email",
                "Nullable(String)",
                "Subscribed member's email; NULL for SLACK targets",
            ),
            col("created_at", "DateTime64(6)", "When the target was added"),
        ],
    },
    Table {
        name: "alert_filters",
        description: "Conditions an alert's signal events must match, stored in Postgres. Conditions within one row are ANDed; an alert fires if any of its rows matches (or always, with no rows).",
        columns: &[
            col("id", "UUID", "Unique id of the filter group"),
            col("alert_id", "UUID", "Id of the alert"),
            col(
                "value",
                "String",
                "JSON array of conditions {column, operator, value}; column is a field of the signal's output",
            ),
            col(
                "created_at",
                "DateTime64(6)",
                "When the filter group was added",
            ),
        ],
    },
    Table {
        name: "table_views",
        description: "Saved views of the UI's data tables, stored in Postgres and shared by the project. A view is its table's column layout plus filters, search and sort.",
        columns: &[
            col("id", "UUID", "Unique id of the view"),
            col(
                "resource",
                "String",
                "Table the view belongs to: traces, spans, sessions, evaluations, evaluation-v1.1 (an evaluation's datapoints), datasets, dataset (a dataset's datapoints), eval-datasets, eval-dataset (an eval dataset's tasks), queues, playgrounds, debugger-sessions, signal-runs, or signal-events:<signal id>",
            ),
            col("name", "String", "View name, unique per resource"),
            col(
                "config",
                "String",
                "View as a JSON object: columnOrder (column ids), columnVisibility ({id: bool}, every column), columnSizing ({id: px}), customColumns ([{name, sql, dataType}]), filters ([{column, operator, value}]), search, sortBy, sortDirection (asc/desc), and isDefault (true on the one view per resource teammates land on). Custom column ids are custom:<name>",
            ),
            col("created_at", "DateTime64(6)", "When the view was created"),
            col(
                "updated_at",
                "DateTime64(6)",
                "When the view was last saved",
            ),
        ],
    },
    Table {
        name: "agents",
        description: "Agents detected by agent versioning, stored in Postgres. Join to agent_versions on agents.id = agent_id, or to traces.agent_versions on agent_hash.",
        columns: &[
            col("id", "UUID", "Unique id of the agent"),
            col(
                "name",
                "Nullable(String)",
                "Name set in the UI; NULL until renamed",
            ),
            col(
                "agent_hash",
                "String",
                "Agent identity, the agent_hash in traces.agent_versions",
            ),
            col(
                "release_mode",
                "UInt8",
                "1 once the agent's versions are decided per release instead of inferred from traces",
            ),
            col("created_at", "DateTime64(6)", "When the agent was detected"),
        ],
    },
    Table {
        name: "agent_versions",
        description: "Versions of each agent, stored in Postgres. Join to traces with FROM traces t ARRAY JOIN agent_versions AS v JOIN agent_versions av ON av.version_hash = tupleElement(v, 'version_hash'), and group by av.shown_version_hash to count a version deleted in the UI under the version it is shown as, like the UI does.",
        columns: &[
            col("id", "UUID", "Unique id of the version"),
            col("agent_id", "UUID", "Agent the version belongs to"),
            col(
                "version_number",
                "Int32",
                "Version number within the agent, from 1, as shown in the UI (v1, v2, ...)",
            ),
            col(
                "version_hash",
                "String",
                "Version identity, the version_hash in traces.agent_versions",
            ),
            col(
                "shown_version_hash",
                "String",
                "For a deleted version, the version_hash of the nearest earlier version still shown; otherwise its own version_hash",
            ),
            col(
                "deleted_at",
                "Nullable(DateTime64(6))",
                "When the version was deleted in the UI; NULL if not deleted",
            ),
            col(
                "created_at",
                "DateTime64(6)",
                "When the version was created",
            ),
        ],
    },
    Table {
        name: "labeling_queue_items",
        description: "Per-item rows of labeling queues.",
        columns: &[
            col("id", "UUID", "Unique id of the queue item"),
            col("queue_id", "UUID", "Id of the labeling queue"),
            col(
                "payload",
                "String",
                "Original seeded {data, target, metadata} as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col(
                "metadata",
                "String",
                "Additional metadata — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            col("status", "UInt8", "0 = unlabeled, 1 = approved"),
            col(
                "edit",
                "String",
                "Current canonical target as stringified JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
            ),
            // Millisecond precision here, unlike every other table's nanoseconds.
            col("created_at", "DateTime64(3,'UTC')", "When created"),
            col("updated_at", "DateTime64(3,'UTC')", "When last updated"),
        ],
    },
];

/// The same table/column/enum data as `build_schema_prompt`, in a structured form.
/// Served by `GET /v1/sql/schema` so `lmnr-cli sql schema` renders live server truth
/// instead of a hand-maintained copy that drifts (it did — see lmnr-ai/lmnr-ts#291).
pub fn schema_payload() -> SqlSchema {
    SqlSchema {
        tables: TABLES,
        enums: ENUMS
            .iter()
            .map(|&(name, values)| EnumDef { name, values })
            .collect(),
    }
}

/// Text printed under one column of the schema block: what the static description cannot say
/// because it differs per project.
pub struct ColumnNote<'a> {
    pub table: &'a str,
    pub column: &'a str,
    /// Empty text prints nothing.
    pub text: &'a str,
}

/// Render the full schema block (`<tables>…</tables><enums>…</enums>`). Compact, one line per column,
/// each followed by the lines of its `notes`. Returned by the MCP `get_sql_schema` tool.
pub fn build_schema_prompt(notes: &[ColumnNote]) -> String {
    let mut out = String::new();
    out.push_str("<tables>\n");
    for table in TABLES {
        out.push_str(&format!("TABLE {} — {}\n", table.name, table.description));
        for c in table.columns {
            out.push_str(&format!("  {} {} — {}\n", c.name, c.ty, c.description));
            let column_notes = notes
                .iter()
                .filter(|note| note.table == table.name && note.column == c.name);
            for line in column_notes.flat_map(|note| note.text.lines()) {
                out.push_str(&format!("    {line}\n"));
            }
        }
        out.push('\n');
    }
    out.push_str("</tables>\n<enums>\n");
    for (name, values) in ENUMS {
        let joined = values
            .iter()
            .map(|v| format!("'{v}'"))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("{name}: {joined}\n"));
    }
    out.push_str("</enums>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_prompt_lists_core_tables() {
        let p = build_schema_prompt(&[]);
        for table in [
            "spans",
            "traces",
            "evaluation_trials",
            "signal_events",
            "clusters",
            "signal_runs",
            "logs",
            "signals",
            "evaluations",
            "datasets",
            "dashboards",
            "dashboard_charts",
            "alerts",
            "alert_targets",
            "alert_filters",
            "table_views",
            "agents",
            "agent_versions",
        ] {
            assert!(
                p.contains(&format!("TABLE {table} ")),
                "missing table {table}"
            );
        }
    }

    #[test]
    fn schema_prompt_surfaces_enum_values() {
        let p = build_schema_prompt(&[]);
        assert!(p.contains("span_type:"));
        assert!(p.contains("'LLM'"));
        assert!(p.contains("status:"));
        assert!(p.contains("'error'"));
    }

    /// The row-drop warning must reach the model on the column lines themselves — that is where the
    /// measured win came from, not from the tool doc alone.
    #[test]
    fn payload_columns_carry_the_large_warning() {
        let p = build_schema_prompt(&[]);
        for line_start in [
            "  input String —",
            "  output String —",
            "  attributes String —",
            "  metadata String —",
            "  agent_input String —",
            "  executor_output String —",
            "  body String —",
        ] {
            let line = p
                .lines()
                .find(|l| l.starts_with(line_start))
                .unwrap_or_else(|| panic!("no column line starting with {line_start:?}"));
            assert!(
                line.contains("LARGE: select as substring(col, 1, 2000)"),
                "payload column missing the LARGE warning: {line}"
            );
        }
        // Small scalar columns stay unannotated — the warning only works if it is rare.
        assert!(!p.contains("  name String — Name of the span — LARGE"));
    }

    /// The warning is written out at each payload column instead of coming from a helper, so this
    /// checks the copies have not drifted: every annotated column carries the sentence verbatim,
    /// and the number of annotated columns is the number we measured.
    #[test]
    fn the_large_warning_is_identical_on_every_payload_column() {
        const NOTE: &str =
            " — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped";
        let annotated: Vec<&Column> = TABLES
            .iter()
            .flat_map(|t| t.columns.iter())
            .filter(|c| c.description.contains("LARGE"))
            .collect();
        assert_eq!(annotated.len(), 27, "payload column count changed");
        for c in annotated {
            assert!(
                c.description.ends_with(NOTE),
                "column {} does not end with the exact warning: {}",
                c.name,
                c.description
            );
        }
    }

    #[test]
    fn every_table_has_columns() {
        for t in TABLES {
            assert!(!t.columns.is_empty(), "table {} has no columns", t.name);
        }
    }

    /// The endpoint payload and the prompt block are two renderings of one
    /// source. If this drifts, `lmnr-cli sql schema` and the MCP tool
    /// description start disagreeing again.
    #[test]
    fn schema_payload_matches_the_prompt_tables() {
        let payload = schema_payload();
        let prompt = build_schema_prompt(&[]);

        assert_eq!(payload.tables.len(), TABLES.len());
        assert_eq!(payload.enums.len(), ENUMS.len());

        for t in payload.tables {
            assert!(
                prompt.contains(&format!("TABLE {} ", t.name)),
                "table {} is in the payload but not the prompt",
                t.name
            );
        }
    }

    /// Several tables have a `metadata` column; a note belongs to one of them.
    #[test]
    fn a_column_note_is_printed_under_its_column_only() {
        let prompt = build_schema_prompt(&[
            ColumnNote {
                table: "traces",
                column: "metadata",
                text: "Keys seen:\nenv String",
            },
            ColumnNote {
                table: "spans",
                column: "attributes",
                text: "",
            },
        ]);
        let lines: Vec<&str> = prompt.lines().collect();
        let noted: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i] == "    Keys seen:")
            .collect();
        assert_eq!(noted.len(), 1, "the note is printed once");
        let at = noted[0];
        assert!(lines[at - 1].starts_with("  metadata String —"));
        assert_eq!(lines[at + 1], "    env String");
        let table = lines[..at]
            .iter()
            .rfind(|line| line.starts_with("TABLE "))
            .expect("a table header precedes the note");
        assert!(table.starts_with("TABLE traces "), "{table}");
        assert_eq!(
            prompt.lines().count(),
            build_schema_prompt(&[]).lines().count() + 2
        );
    }

    #[test]
    fn schema_payload_serializes_with_renamed_fields() {
        let json = serde_json::to_value(schema_payload()).expect("payload serializes");

        let spans = json["tables"]
            .as_array()
            .expect("tables is an array")
            .iter()
            .find(|t| t["name"] == "spans")
            .expect("spans table is present");

        let col = spans["columns"]
            .as_array()
            .expect("columns is an array")
            .first()
            .expect("spans has columns");
        assert!(col["type"].is_string(), "column exposes `type`, not `ty`");
        assert!(
            col["description"].is_string(),
            "column exposes `description`, not `desc`"
        );

        let enums = json["enums"].as_array().expect("enums is an array");
        assert!(
            enums.iter().any(|e| e["name"] == "span_type"),
            "span_type enum is present"
        );
    }
}

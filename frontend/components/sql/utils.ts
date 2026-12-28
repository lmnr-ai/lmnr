import {
  autocompletion,
  type CompletionContext,
  completionKeymap,
  type CompletionResult,
} from "@codemirror/autocomplete";
import {
  keywordCompletionSource,
  schemaCompletionSource,
  sql,
  type SQLConfig,
  type SQLNamespace,
} from "@codemirror/lang-sql";
import { highlightSelectionMatches, search } from "@codemirror/search";
import { Prec } from "@codemirror/state";
import { EditorView, keymap, tooltips } from "@codemirror/view";
import { tags as t } from "@lezer/highlight";
import { createTheme, type CreateThemeOptions } from "@uiw/codemirror-themes";

import { BUILT_IN_PARAMETERS, findParameterRefs } from "@/components/sql/parameters";
import {
  ClickHouseDialect,
  clickhouseFunctions,
  createIdentifierHighlighter,
  isInsideString,
  signatureHelp,
} from "@/components/ui/content-renderer/lang-clickhouse";
import { defaultThemeSettings } from "@/components/ui/content-renderer/utils";

// Finite-set values for String/UInt8 columns. Used by both the AI prompt
// builder and the editor autocomplete to constrain `<column> = ` literals.
export const enumValues = {
  span_type: ["DEFAULT", "LLM", "EXECUTOR", "EVALUATOR", "EVALUATION", "TOOL", "HUMAN_EVALUATOR", "CACHED", "UNKNOWN"],
  trace_type: ["DEFAULT", "EVALUATION", "PLAYGROUND"],
  status: ["success", "error"],
  signal_run_status: ["PENDING", "PROCESSING", "COMPLETED", "FAILED", "UNKNOWN"],
  signal_run_mode: ["BATCH", "REALTIME", "UNKNOWN"],
  signal_run_source: ["REALTIME", "BACKFILL", "API", "SQL_ANALYSIS", "LEGACY_GATEWAY"],
  trajectory_role: ["system", "user", "assistant", "tool", "tool_definitions", "other"],
} as const satisfies Record<string, readonly string[]>;

type EnumType = keyof typeof enumValues;

interface ColumnSchema {
  name: string;
  type: string;
  description: string;
  // Names an entry in `enumValues` when `type` is `String`/`UInt8` but values are constrained.
  enumType?: EnumType;
}

export interface TableSchema {
  description: string;
  columns: ColumnSchema[];
}

export interface SQLSchemaConfig {
  tables?: string[];
  customTables?: Record<string, TableSchema>;
}

// Source of truth for the SQL editor schema (autocomplete + AI prompt schema text).
const tableSchemas: Record<string, TableSchema> = {
  spans: {
    description: "Individual spans within traces, containing timing, tokens, costs, and LLM-specific data",
    columns: [
      { name: "span_id", type: "UUID", description: "Unique identifier for the span" },
      {
        name: "status",
        type: "String",
        enumType: "status",
        description: "Normalized status of the span. One of 'success' or 'error'",
      },
      { name: "name", type: "String", description: "Name of the span" },
      { name: "path", type: "String", description: "Hierarchical path of the span (e.g., 'outer.inner')" },
      { name: "parent_span_id", type: "UUID", description: "ID of the parent span" },
      {
        name: "span_type",
        type: "String",
        enumType: "span_type",
        description: "Stringified enum value of the span type",
      },
      { name: "start_time", type: "DateTime64(9, 'UTC')", description: "When the span started" },
      { name: "end_time", type: "DateTime64(9, 'UTC')", description: "When the span ended" },
      { name: "duration", type: "Float64", description: "Duration in seconds (end_time - start_time)" },
      { name: "input", type: "String", description: "Input data for the span as a stringified JSON" },
      { name: "output", type: "String", description: "Output data from the span as a stringified JSON" },
      {
        name: "input_preview",
        type: "String",
        description: "Same as input, except that a large input of a non-LLM span is a truncated JSON preview",
      },
      {
        name: "output_preview",
        type: "String",
        description: "Same as output, except that a large output of a non-LLM span is a truncated JSON preview",
      },
      { name: "request_model", type: "String", description: "LLM model specified in the request" },
      { name: "response_model", type: "String", description: "LLM model returned in the response" },
      {
        name: "model",
        type: "String",
        description: "LLM model used. Is a coalesce of request_model and response_model",
      },
      { name: "provider", type: "String", description: "LLM provider, e.g. openai, anthropic, etc." },
      { name: "input_tokens", type: "UInt64", description: "Number of input tokens" },
      { name: "output_tokens", type: "UInt64", description: "Number of output tokens" },
      { name: "total_tokens", type: "UInt64", description: "Total tokens used" },
      {
        name: "cache_read_input_tokens",
        type: "UInt64",
        description: "Tokens read from prompt cache. LLM spans only",
      },
      {
        name: "cache_creation_input_tokens",
        type: "UInt64",
        description: "Tokens written to prompt cache. LLM spans only",
      },
      { name: "reasoning_tokens", type: "UInt64", description: "Reasoning tokens. LLM spans only" },
      { name: "input_cost", type: "Float64", description: "Cost for input tokens" },
      { name: "output_cost", type: "Float64", description: "Cost for output tokens" },
      { name: "total_cost", type: "Float64", description: "Total cost of the span" },
      { name: "attributes", type: "String", description: "Span attributes as stringified JSON" },
      { name: "trace_id", type: "UUID", description: "ID of the trace" },
      {
        name: "tags",
        type: "Array(String)",
        description: "Tags associated with the span as an array of strings",
      },
      {
        name: "events",
        type: "Array(Tuple(timestamp Int64, name String, attributes String))",
        description: "Events associated with the span",
      },
      {
        name: "tool_definitions",
        type: "String",
        description: "Tool definitions available to the LLM span as stringified JSON",
      },
    ],
  },
  traces: {
    description: "Top-level trace records aggregating span data with session and user context",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the trace" },
      {
        name: "trace_type",
        type: "String",
        enumType: "trace_type",
        description: "Stringified enum value of the trace type",
      },
      { name: "metadata", type: "String", description: "Trace metadata as stringified JSON" },
      { name: "start_time", type: "DateTime64(9, 'UTC')", description: "When the trace started" },
      { name: "end_time", type: "DateTime64(9, 'UTC')", description: "When the trace ended" },
      { name: "duration", type: "Float64", description: "Duration in seconds (end_time - start_time)" },
      { name: "input_tokens", type: "Int64", description: "Number of input tokens" },
      { name: "output_tokens", type: "Int64", description: "Number of output tokens" },
      { name: "total_tokens", type: "Int64", description: "Total tokens used" },
      {
        name: "cache_read_input_tokens",
        type: "Int64",
        description: "Tokens read from prompt cache (summed across LLM spans)",
      },
      {
        name: "cache_creation_input_tokens",
        type: "Int64",
        description: "Tokens written to prompt cache (summed across LLM spans)",
      },
      {
        name: "reasoning_tokens",
        type: "Int64",
        description: "Reasoning tokens (summed across LLM spans)",
      },
      { name: "input_cost", type: "Float64", description: "Cost for input tokens" },
      { name: "output_cost", type: "Float64", description: "Cost for output tokens" },
      { name: "total_cost", type: "Float64", description: "Total cost of the span" },
      {
        name: "status",
        type: "String",
        enumType: "status",
        description:
          "Normalized status of the trace. 'error' if any span in the trace has status 'error', otherwise 'success'",
      },
      { name: "user_id", type: "String", description: "User ID sent with the trace" },
      { name: "session_id", type: "String", description: "Session identifier" },
      { name: "top_span_id", type: "UUID", description: "ID of the top-level span" },
      { name: "top_span_name", type: "String", description: "Name of the top-level span" },
      {
        name: "top_span_type",
        type: "String",
        enumType: "span_type",
        description: "Stringified enum value of the top-level span type",
      },
      {
        name: "tags",
        type: "Array(String)",
        description: "Union of all span-level tags from spans inside the trace",
      },
      {
        name: "trace_tags",
        type: "Array(String)",
        description: "Tags applied directly to the trace (independent of span-level tags)",
      },
      {
        name: "span_names",
        type: "Array(String)",
        description: "De-duplicated list of span names produced anywhere in the trace",
      },
      {
        name: "agent_input",
        type: "String",
        description: "Extracted agent task / user input for the trace as stringified JSON or raw string",
      },
      { name: "has_browser_session", type: "Bool", description: "Whether the trace has a browser session" },
      {
        name: "signal_events",
        type: "Array(Tuple(event_id UUID, signal_id UUID, severity UInt8, payload String, timestamp DateTime64(9, 'UTC'), updated_at DateTime64(9, 'UTC')))",
        description:
          "Signal events that fired on this trace, read from signal_events when the query runs, so discarded events and those of deleted signals are excluded. ARRAY JOIN signal_events AS e to unnest, then read e.payload. Reading this column scans the project's signal events created since the query's earliest start_time, so narrow by time first. e.timestamp is when the event fired, e.updated_at when it last changed; signal names live in the signals table, join on signal_id. e.payload is the full event JSON — LARGE: select as substring(col, 1, 2000), never raw, or the row is dropped",
      },
      {
        name: "clusters",
        type: "Array(Tuple(id UUID, signal_id UUID, name String, level UInt8, parent_id UUID, num_signal_events UInt32, created_at DateTime64(9), updated_at DateTime64(9)))",
        description:
          "Named clusters (L1 and ancestors) this trace's signal events belong to. Prefer this over joining signal_events to clusters. Ancestors are already included as their own elements; walk between them with parent_id. num_signal_events counts the whole cluster, not this trace",
      },
      {
        name: "agent_versions",
        type: "Array(Tuple(agent_hash String, version_hash String, model String))",
        description:
          "Agent versions that ran in this trace, one element per (agent, version, model) seen. ARRAY JOIN agent_versions AS v to compare error rates or signal events across versions and models",
      },
      {
        name: "release",
        type: "String",
        description:
          "Release of the code that produced the trace, as sent by the SDK (usually the short git SHA). Empty when the SDK sent none",
      },
    ],
  },
  trace_outputs: {
    description:
      "Extracted final agent output per trace: the output messages of the last LLM call on the trace's main-agent path",
    columns: [
      { name: "trace_id", type: "UUID", description: "ID of the trace" },
      {
        name: "updated_at",
        type: "DateTime64(9, 'UTC')",
        description: "End time of the span the output was extracted from",
      },
      {
        name: "agent_output",
        type: "Array(String)",
        description: "Output messages of the trace's final LLM call, one stringified JSON message per element",
      },
    ],
  },
  trajectories: {
    description:
      "The LLM conversation of each trace: every message its LLM calls sent or produced, once each, in the order the model first saw them. Filter by trace_id (= or IN a traces subquery); a start_time range alone reads every LLM span of the project",
    columns: [
      { name: "trace_id", type: "UUID", description: "ID of the trace" },
      {
        name: "start_time",
        type: "DateTime64(9, 'UTC')",
        description: "Start time of the trace's first LLM call",
      },
      {
        name: "trajectory",
        type: "String",
        description:
          "JSON array of messages, each {span_id, is_output, position, role, message}; message is stored as the instrumentation sent it. Assistant turns resent as history are left out",
      },
    ],
  },
  trajectory_messages: {
    description:
      "The same messages as trajectories, one row per message; order a trace's messages by message_index. Filtering on role (= or IN) also skips reading the other messages' content, e.g. large tool results. Filter by trace_id (= or IN a traces subquery)",
    columns: [
      { name: "trace_id", type: "UUID", description: "ID of the trace" },
      {
        name: "start_time",
        type: "DateTime64(9, 'UTC')",
        description: "Start time of the trace's first LLM call",
      },
      {
        name: "message_index",
        type: "UInt32",
        description:
          "Order of the message in the trace's conversation (gaps where resent assistant turns were left out)",
      },
      { name: "span_id", type: "UUID", description: "The LLM span the message first appeared in" },
      { name: "is_output", type: "Bool", description: "Whether the message was that span's output" },
      { name: "position", type: "UInt32", description: "Index of the message in the span's input or output" },
      { name: "role", type: "String", description: "Role of the message", enumType: "trajectory_role" },
      { name: "message", type: "String", description: "The message as the instrumentation sent it (JSON)" },
    ],
  },
  dataset_datapoints: {
    description: "Data points in datasets with input data, targets, and metadata",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the dataset datapoint" },
      { name: "created_at", type: "DateTime64(9, 'UTC')", description: "When the dataset datapoint was created" },
      { name: "dataset_id", type: "UUID", description: "Unique identifier for the dataset" },
      { name: "dataset_name", type: "String", description: "Name of the dataset" },
      { name: "data", type: "String", description: "Input data for the dataset datapoint" },
      { name: "target", type: "String", description: "Target/expected output" },
      { name: "metadata", type: "String", description: "Additional metadata" },
      {
        name: "task_id",
        type: "String",
        description: "Task id evaluations group trials by; unique within the dataset",
      },
    ],
  },
  dataset_datapoint_versions: {
    description: "Versioned snapshots of dataset datapoints",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the dataset datapoint" },
      {
        name: "created_at",
        type: "DateTime64(9, 'UTC')",
        description: "When the dataset datapoint version was created",
      },
      { name: "dataset_id", type: "UUID", description: "Unique identifier for the dataset" },
      { name: "dataset_name", type: "String", description: "Name of the dataset" },
      { name: "data", type: "String", description: "Input data for the dataset datapoint" },
      { name: "target", type: "String", description: "Target/expected output" },
      { name: "metadata", type: "String", description: "Additional metadata" },
      {
        name: "task_id",
        type: "String",
        description: "Task id evaluations group trials by; unique within the dataset",
      },
    ],
  },
  evaluation_trials: {
    description:
      "Results from evaluations, one row per trial, including scores, executor output, and trace data. `evaluation_datapoints` is an alias",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the evaluation datapoint" },
      { name: "evaluation_id", type: "UUID", description: "Unique identifier for the evaluation" },
      { name: "evaluation_name", type: "String", description: "Name of the evaluation" },
      { name: "trace_id", type: "UUID", description: "Unique identifier for the trace" },
      { name: "created_at", type: "DateTime64(9, 'UTC')", description: "When the Trial was first saved" },
      { name: "data", type: "String", description: "Input data for the evaluation datapoint" },
      { name: "target", type: "String", description: "Target/expected output" },
      { name: "metadata", type: "String", description: "Additional metadata as stringified JSON" },
      { name: "executor_output", type: "String", description: "Output from the executor" },
      { name: "index", type: "UInt64", description: "Index of the evaluation datapoint within the evaluation" },
      {
        name: "task_id",
        type: "String",
        description: "Task (test case) id; rows sharing a task_id within an evaluation are repeated trials of one task",
      },
      {
        name: "task_version_hash",
        type: "String",
        description:
          "Content hash of the eval dataset task version the trial ran ('' if unknown); the task's name is metadata.dataset_task",
      },
      { name: "group_id", type: "String", description: "Group identifier of the evaluation run" },
      {
        name: "scores",
        type: "String",
        description: "Scores for the evaluation datapoint as a stringified JSON object from score name to value",
      },
      { name: "updated_at", type: "DateTime64(9, 'UTC')", description: "When the Trial was last updated" },
      {
        name: "dataset_id",
        type: "UUID",
        description: "Unique identifier for the dataset. Nil if the evaluation datapoint is not linked to a dataset",
      },
      {
        name: "dataset_datapoint_id",
        type: "UUID",
        description:
          "Unique identifier for the dataset datapoint. Nil if the evaluation datapoint is not linked to a dataset datapoint",
      },
      {
        name: "dataset_datapoint_created_at",
        type: "DateTime64(9, 'UTC')",
        description:
          "When the dataset datapoint was created. Unix epoch if the evaluation datapoint is not linked to a dataset datapoint",
      },
      { name: "duration", type: "Float64", description: "Duration in seconds from associated trace" },
      { name: "input_cost", type: "Float64", description: "Cost for input tokens from associated trace" },
      { name: "output_cost", type: "Float64", description: "Cost for output tokens from associated trace" },
      { name: "total_cost", type: "Float64", description: "Total cost from associated trace" },
      { name: "start_time", type: "DateTime64(9, 'UTC')", description: "When the trace started" },
      { name: "end_time", type: "DateTime64(9, 'UTC')", description: "When the trace ended" },
      { name: "input_tokens", type: "Int64", description: "Number of input tokens from associated trace" },
      { name: "output_tokens", type: "Int64", description: "Number of output tokens from associated trace" },
      { name: "total_tokens", type: "Int64", description: "Total tokens used from associated trace" },
      {
        name: "trace_status",
        type: "String",
        enumType: "status",
        description: "Status of the associated trace. One of 'success' or 'error'",
      },
      { name: "trace_metadata", type: "String", description: "Metadata from the associated trace as stringified JSON" },
      { name: "trace_tags", type: "Array(String)", description: "Tags from the associated trace" },
      { name: "top_span_id", type: "UUID", description: "ID of the top-level span of the associated trace" },
      {
        name: "trace_spans",
        type: "Array(Tuple(name String, duration Float64, type String))",
        description: "Spans from the associated trace",
      },
    ],
  },
  signal_runs: {
    description: "Execution records for signals with status and error information",
    columns: [
      { name: "signal_id", type: "UUID", description: "Unique identifier for the signal" },
      { name: "job_id", type: "UUID", description: "Unique identifier for the job" },
      { name: "trigger_id", type: "UUID", description: "Unique identifier for the trigger" },
      { name: "run_id", type: "UUID", description: "Unique identifier for the run" },
      { name: "trace_id", type: "UUID", description: "Unique identifier for the trace" },
      {
        name: "status",
        type: "String",
        enumType: "signal_run_status",
        description:
          "Pipeline stage of the signal run: 'PENDING' (elected, waiting on the agent), 'PROCESSING' (agent running), 'COMPLETED', 'FAILED'",
      },
      {
        name: "mode",
        type: "String",
        enumType: "signal_run_mode",
        description: "Legacy: 'REALTIME' on every new run, 'BATCH' only on older rows. Use source to tell runs apart",
      },
      {
        name: "source",
        type: "String",
        enumType: "signal_run_source",
        description:
          "Where the run comes from: 'REALTIME' (a trigger fired on a trace), 'BACKFILL' (a backfill job), 'API' (the Signals API; nil trace_id, and nil signal_id for inline signals), 'SQL_ANALYSIS' (a signal() question in a SQL query; nil signal_id), 'LEGACY_GATEWAY' (a self-hosted instance's call through the signals gateway)",
      },
      { name: "event_id", type: "UUID", description: "Unique identifier for the event" },
      { name: "error_message", type: "String", description: "Error message if the run failed" },
      { name: "updated_at", type: "DateTime64(9, 'UTC')", description: "When the signal run was last updated" },
      { name: "input_tokens", type: "UInt32", description: "Input tokens spent evaluating the signal" },
      {
        name: "cache_read_tokens",
        type: "UInt32",
        description: "Cached input tokens read (a subset of input_tokens)",
      },
      { name: "output_tokens", type: "UInt32", description: "Output tokens produced by the signal" },
    ],
  },
  signal_events: {
    description: "Events emitted by signals during execution",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the signal event" },
      { name: "signal_id", type: "UUID", description: "Unique identifier for the signal" },
      { name: "signal_name", type: "String", description: "Current name of the signal" },
      { name: "trace_id", type: "UUID", description: "Unique identifier for the trace" },
      { name: "run_id", type: "UUID", description: "Unique identifier for the run" },
      { name: "name", type: "String", description: "Alias of signal_name, kept for older queries" },
      { name: "payload", type: "String", description: "Payload of the signal event as stringified JSON" },
      { name: "timestamp", type: "DateTime64(9, 'UTC')", description: "When the signal event occurred" },
      {
        name: "severity",
        type: "UInt8",
        description: "Numeric severity level. 0 = INFO, 1 = WARNING, 2 = CRITICAL",
      },
      {
        name: "clusters",
        type: "Array(UUID)",
        description: "Cluster IDs this event belongs to. Excludes L0 clusters",
      },
      {
        name: "leaf_clusters",
        type: "Array(UUID)",
        description: "L1 (finest named) cluster IDs this event belongs to",
      },
      {
        name: "cluster_details",
        type: "Array(Tuple(id UUID, name String, level UInt8))",
        description: "Named clusters this event belongs to, with name and level. Excludes L0 clusters",
      },
      {
        name: "signal_version",
        type: "UInt32",
        description: "Signal definition version that produced the event. 0 predates versioning",
      },
    ],
  },
  signals: {
    description:
      "Signal definitions stored in Postgres: prompt, output fields, model, and current version. Join to signal_events, signal_runs, or traces.signal_events on signals.id = signal_id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the signal" },
      { name: "name", type: "String", description: "Signal name, unique per project" },
      { name: "prompt", type: "String", description: "Signal definition prompt" },
      {
        name: "fields",
        type: "String",
        description:
          "The signal's output fields, as a JSON list of {name, type, description?, options?}; each event's payload has one key per field",
      },
      { name: "metadata", type: "String", description: "Signal metadata, as a JSON object" },
      {
        name: "llm_model",
        type: "Nullable(String)",
        description: "Model the signal runs on; NULL when it uses the deployment default",
      },
      { name: "created_at", type: "DateTime64(6)", description: "When the signal was created" },
      { name: "version", type: "Int32", description: "Current definition version" },
    ],
  },
  evaluations: {
    description:
      "Evaluations stored in Postgres: name, group and metadata. Join to evaluation_datapoints on evaluations.id = evaluation_id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the evaluation" },
      { name: "name", type: "String", description: "Evaluation name" },
      { name: "group_id", type: "String", description: "Group the evaluation belongs to" },
      { name: "metadata", type: "Nullable(String)", description: "Evaluation metadata, as a JSON object" },
      { name: "created_at", type: "DateTime64(6)", description: "When the evaluation was created" },
    ],
  },
  datasets: {
    description: "Datasets stored in Postgres. Join to dataset_datapoints on datasets.id = dataset_id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the dataset" },
      { name: "name", type: "String", description: "Dataset name" },
      { name: "indexed_on", type: "Nullable(String)", description: "Legacy indexing setting, unused; usually NULL" },
      { name: "created_at", type: "DateTime64(6)", description: "When the dataset was created" },
    ],
  },
  dashboards: {
    description: "Project dashboards stored in Postgres. Join to dashboard_charts on dashboards.id = dashboard_id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the dashboard" },
      { name: "name", type: "String", description: "Dashboard name" },
      { name: "created_at", type: "DateTime64(6)", description: "When the dashboard was created" },
    ],
  },
  dashboard_charts: {
    description:
      "Charts on project dashboards, stored in Postgres. The grid is 12 columns wide; settings.layout holds {x, y, w, h} in grid units",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the chart" },
      { name: "dashboard_id", type: "UUID", description: "Id of the dashboard the chart is on" },
      { name: "name", type: "String", description: "Chart title" },
      { name: "query", type: "String", description: "SQL the chart runs, with time-range parameters" },
      {
        name: "settings",
        type: "String",
        description: "Chart settings as a JSON object: {config, layout, queryStructure}",
      },
      { name: "created_at", type: "DateTime64(6)", description: "When the chart was created" },
    ],
  },
  alerts: {
    description:
      "Signal alerts stored in Postgres. Join to alert_targets and alert_filters on alerts.id = alert_id, and to signals on alerts.signal_id = signals.id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the alert" },
      { name: "name", type: "String", description: "Alert name" },
      { name: "type", type: "String", description: "SIGNAL_EVENT or NEW_CLUSTER" },
      { name: "signal_id", type: "UUID", description: "Id of the signal the alert watches" },
      {
        name: "metadata",
        type: "String",
        description:
          "Alert settings as a JSON object: severities (0 info, 1 warning, 2 critical), skipSimilar, disabled",
      },
      { name: "created_at", type: "DateTime64(6)", description: "When the alert was created" },
    ],
  },
  alert_targets: {
    description: "Where alerts are delivered, stored in Postgres: one row per Slack channel or subscribed member email",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the target" },
      { name: "alert_id", type: "UUID", description: "Id of the alert" },
      { name: "type", type: "String", description: "SLACK or EMAIL" },
      { name: "channel_id", type: "Nullable(String)", description: "Slack channel id" },
      { name: "channel_name", type: "Nullable(String)", description: "Slack channel name" },
      { name: "email", type: "Nullable(String)", description: "Subscribed member's email" },
      { name: "created_at", type: "DateTime64(6)", description: "When the target was added" },
    ],
  },
  alert_filters: {
    description:
      "Conditions an alert's signal events must match, stored in Postgres. Conditions in a row are ANDed; rows are ORed",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the filter group" },
      { name: "alert_id", type: "UUID", description: "Id of the alert" },
      { name: "value", type: "String", description: "JSON array of conditions {column, operator, value}" },
      { name: "created_at", type: "DateTime64(6)", description: "When the filter group was added" },
    ],
  },
  table_views: {
    description:
      "Saved views of the app's data tables, stored in Postgres and shared by the project: column layout plus filters, search and sort",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the view" },
      {
        name: "resource",
        type: "String",
        description:
          "Table the view belongs to: traces, spans, sessions, evaluations, datasets, … or signal-events:<signal id>",
      },
      { name: "name", type: "String", description: "View name, unique per table" },
      {
        name: "config",
        type: "String",
        description:
          "View as a JSON object: columnOrder, columnVisibility, columnSizing, customColumns, filters, search, sortBy, sortDirection, isDefault",
      },
      { name: "created_at", type: "DateTime64(6)", description: "When the view was created" },
      { name: "updated_at", type: "DateTime64(6)", description: "When the view was last saved" },
    ],
  },
  agents: {
    description:
      "Agents detected by agent versioning, stored in Postgres. Join to agent_versions on agents.id = agent_id",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the agent" },
      { name: "name", type: "Nullable(String)", description: "Name set in the UI; NULL until renamed" },
      { name: "agent_hash", type: "String", description: "Agent identity, the agent_hash in traces.agent_versions" },
      { name: "release_mode", type: "UInt8", description: "1 once versions are decided per release" },
      { name: "created_at", type: "DateTime64(6)", description: "When the agent was detected" },
    ],
  },
  agent_versions: {
    description:
      "Versions of each agent, stored in Postgres. Join to traces.agent_versions on version_hash; group by shown_version_hash to count deleted versions under the version they are shown as",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the version" },
      { name: "agent_id", type: "UUID", description: "Id of the agent" },
      { name: "version_number", type: "Int32", description: "Version number shown in the UI (v1, v2, …)" },
      {
        name: "version_hash",
        type: "String",
        description: "Version identity, the version_hash in traces.agent_versions",
      },
      {
        name: "shown_version_hash",
        type: "String",
        description:
          "For a deleted version, the version_hash of the nearest earlier version still shown; otherwise its own",
      },
      {
        name: "deleted_at",
        type: "Nullable(DateTime64(6))",
        description: "When the version was deleted in the UI; NULL if not deleted",
      },
      { name: "created_at", type: "DateTime64(6)", description: "When the version was created" },
    ],
  },
  clusters: {
    description: "Clusters of similar signal events, grouped into a hierarchy. Excludes L0 clusters",
    columns: [
      { name: "id", type: "UUID", description: "Unique identifier for the cluster" },
      { name: "signal_id", type: "UUID", description: "Unique identifier for the signal the cluster belongs to" },
      { name: "name", type: "String", description: "Human-readable name of the cluster" },
      {
        name: "level",
        type: "UInt8",
        description: "Level of the cluster in the hierarchy. Higher levels are coarser groupings",
      },
      { name: "parent_id", type: "UUID", description: "ID of the parent cluster. Nil UUID for top-level clusters" },
      {
        name: "num_signal_events",
        type: "UInt32",
        description: "Number of clustered event summaries in the cluster (an event contributes once per summary)",
      },
      { name: "num_children_clusters", type: "UInt16", description: "Number of immediate child clusters" },
      { name: "created_at", type: "DateTime64(9, 'UTC')", description: "When the cluster was created" },
      { name: "updated_at", type: "DateTime64(9, 'UTC')", description: "When the cluster was last updated" },
    ],
  },
  logs: {
    description: "Log entries with severity, body, and trace correlation",
    columns: [
      { name: "log_id", type: "UUID", description: "Unique identifier for the log" },
      { name: "time", type: "DateTime64(9, 'UTC')", description: "When the log occurred" },
      { name: "observed_time", type: "DateTime64(9, 'UTC')", description: "When the log was observed" },
      { name: "severity_number", type: "UInt8", description: "Severity number of the log" },
      { name: "severity_text", type: "String", description: "Severity text of the log" },
      { name: "body", type: "String", description: "Body of the log" },
      { name: "attributes", type: "String", description: "Attributes of the log as stringified JSON" },
      { name: "trace_id", type: "UUID", description: "Unique identifier for the trace" },
      { name: "span_id", type: "UUID", description: "Unique identifier for the span" },
      { name: "flags", type: "UInt32", description: "Flags for the log" },
      { name: "event_name", type: "String", description: "Event name of the log" },
    ],
  },
};

// --- String / option helpers -------------------------------------------------
const matchesSearch = (text: string, search: string) => text.toLowerCase().includes(search);
const startsWithSearch = (text: string, search: string) => text.toLowerCase().startsWith(search.toLowerCase());
const createOption = (label: string, type: string, info: string, apply?: string) => ({
  label,
  type,
  info,
  apply: apply ?? label,
});

// --- Enum metadata derived from tableSchemas ---------------------------------
// columnName (lc) -> enums it can be (`status` is both `status` and `signal_run_status`).
const columnEnumMap = new Map<string, Set<EnumType>>();
// enumName -> `table.column` sources, used for info tooltips.
const enumUsageMap = new Map<EnumType, string[]>();
const allEnumTypes: EnumType[] = [];
Object.entries(tableSchemas).forEach(([table, { columns }]) => {
  columns.forEach((col) => {
    if (!col.enumType) return;
    const key = col.name.toLowerCase();
    if (!columnEnumMap.has(key)) columnEnumMap.set(key, new Set());
    columnEnumMap.get(key)!.add(col.enumType);
    if (!enumUsageMap.has(col.enumType)) {
      enumUsageMap.set(col.enumType, []);
      allEnumTypes.push(col.enumType);
    }
    enumUsageMap.get(col.enumType)!.push(`${table}.${col.name}`);
  });
});

const enumValuesList = (et: EnumType) => enumValues[et].map((v) => `'${v}'`).join(", ");
const enumInfo = (et: EnumType) => `${et} enum — used in ${(enumUsageMap.get(et) ?? []).join(", ") || et}`;

// Detail / info for a single column (table-scoped path).
const columnDetail = (col: ColumnSchema) => col.enumType ?? col.type;
const columnInfo = (col: ColumnSchema) =>
  col.enumType ? `${col.description}\nAllowed values: ${enumValuesList(col.enumType)}` : col.description;

// --- Enum context detection: `<enum_col> = …` anchored to cursor -------------
// Anchored to `$` so `WHERE status = 'x' AND mode = '` resolves to `mode`.
const enumColumnNamesPattern = Array.from(columnEnumMap.keys())
  .map((k) => k.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
  .join("|");
const enumContextRegex = new RegExp(`\\b(${enumColumnNamesPattern})\\s*=\\s*[^=\\n]*$`, "i");
const matchEnumColumn = (textBefore: string): string | null =>
  textBefore.match(enumContextRegex)?.[1]?.toLowerCase() ?? null;

// Build enum-value options for one or more enum types, deduped by value.
const buildEnumOptions = (enumTypes: Iterable<EnumType>, partial: string, apply: (value: string) => string) => {
  const seen = new Set<string>();
  const options: ReturnType<typeof createOption>[] = [];
  for (const et of enumTypes) {
    for (const value of enumValues[et]) {
      if (seen.has(value) || !matchesSearch(value, partial)) continue;
      seen.add(value);
      options.push(createOption(value, "enum", enumInfo(et), apply(value)));
    }
  }
  return options;
};

// --- Misc completion sources --------------------------------------------------
const clickhouseFunctionCompletions = (searchTerm: string) =>
  clickhouseFunctions
    .filter((fn) => matchesSearch(fn.name, searchTerm))
    .map((fn) => createOption(fn.name, "function", `ClickHouse function: ${fn.description}`));

const customCompletions = (textBefore: string, searchTerm: string) => {
  const enumColumn = matchEnumColumn(textBefore);
  if (enumColumn) {
    const enumTypes = columnEnumMap.get(enumColumn);
    if (enumTypes) return buildEnumOptions(enumTypes, searchTerm, (v) => `'${v}'`);
  }
  return [...buildEnumOptions(allEnumTypes, searchTerm, (v) => `'${v}'`), ...clickhouseFunctionCompletions(searchTerm)];
};

// --- Query parameters ---------------------------------------------------------
// Completing on `{` is the main way anyone discovers parameters exist, so it offers the built-ins
// plus any name already in the query, and applies the full `{name:Type}` form.
const parameterCompletions = (docText: string, partial: string) => {
  const declared = new Map<string, string>(
    Object.entries(BUILT_IN_PARAMETERS).map(([name, spec]) => [name, spec.declaredType])
  );
  for (const ref of findParameterRefs(docText)) {
    if (!declared.has(ref.name)) declared.set(ref.name, ref.declaredType);
  }

  return Array.from(declared.entries())
    .filter(([name]) => matchesSearch(name, partial))
    .map(([name, declaredType]) => ({
      label: `{${name}:${declaredType}}`,
      type: "variable",
      detail: "parameter",
      info:
        BUILT_IN_PARAMETERS[name]?.description ??
        "Query parameter. Give it a value in the parameters bar below the editor.",
      apply: `{${name}:${declaredType}}`,
    }));
};

// --- Sorting -----------------------------------------------------------------
const relevanceScore = (label: string, search: string) => {
  const a = label.toLowerCase();
  const b = search.toLowerCase();
  if (a === b) return 0;
  if (a.startsWith(b)) return 1;
  return 2;
};
const sortByRelevance = (options: any[], searchTerm: string) =>
  options.sort(
    (a, b) =>
      relevanceScore(a.label, searchTerm) - relevanceScore(b.label, searchTerm) || a.label.localeCompare(b.label)
  );

// Old names the query engine still accepts. Kept out of `tableSchemas` so autocomplete and
// the AI prompt list each table once; `config.tables` may still scope by the old name.
const tableAliases: Record<string, string> = {
  evaluation_datapoints: "evaluation_trials",
};

// Filters default tables to `config.tables` (if set) and merges `customTables`.
export function resolveTableSchemas(config?: SQLSchemaConfig): Record<string, TableSchema> {
  const base = config?.tables
    ? Object.fromEntries(
        config.tables
          .map((t) => [t, tableSchemas[t] ?? tableSchemas[tableAliases[t]]] as const)
          .filter(([, schema]) => schema !== undefined)
      )
    : { ...tableSchemas };
  return config?.customTables ? { ...base, ...config.customTables } : base;
}

function createScopedCompletionSource(scopedSchemas: Record<string, TableSchema>, knownIds: Set<string>) {
  const sqlSchema: SQLNamespace = Object.fromEntries(
    Object.entries(scopedSchemas).map(([tableName, tableData]) => [
      tableName,
      tableData.columns.map((col) =>
        col.name !== "*"
          ? {
              label: col.name,
              type: "property",
              detail: columnDetail(col),
              info: columnInfo(col),
            }
          : col.name
      ),
    ])
  );

  const sqlConfig: SQLConfig = {
    dialect: ClickHouseDialect,
    schema: sqlSchema,
    upperCaseKeywords: true,
  };

  const sqlSchemaCompletions = schemaCompletionSource(sqlConfig);
  const sqlKeywordCompletions = keywordCompletionSource(ClickHouseDialect, true);

  const generateTableCompletions = (searchTerm: string) =>
    Object.entries(scopedSchemas)
      .filter(([tableName]) => startsWithSearch(tableName, searchTerm))
      .map(([tableName, tableData]) => ({
        label: tableName,
        type: "type",
        detail: "table",
        info: tableData.description,
        boost: 2,
      }));

  // Cross-table column completions. Renders per-enum breakdown when the same
  // column name (e.g. `status`) carries different enums across tables.
  const generateAllColumnCompletions = (searchTerm: string) => {
    const grouped = new Map<string, Array<{ table: string; col: ColumnSchema }>>();
    Object.entries(scopedSchemas).forEach(([table, { columns }]) => {
      columns
        .filter((col) => col.name !== "*" && startsWithSearch(col.name, searchTerm))
        .forEach((col) => {
          const arr = grouped.get(col.name) ?? [];
          arr.push({ table, col });
          grouped.set(col.name, arr);
        });
    });

    return Array.from(grouped.entries()).map(([name, entries]) => {
      const tables = Array.from(new Set(entries.map((e) => e.table))).join(", ");
      const enums = new Map<EnumType, string[]>();
      const plain: string[] = [];
      entries.forEach(({ table, col }) => {
        const src = `${table}.${col.name}`;
        if (!col.enumType) plain.push(src);
        else {
          if (!enums.has(col.enumType)) enums.set(col.enumType, []);
          enums.get(col.enumType)!.push(src);
        }
      });

      const rep = entries[0].col;
      let detail = rep.type;
      let info = `Found in: ${tables}\n${rep.description}`;
      if (enums.size === 1) {
        const [et] = enums.keys();
        detail = et;
        info = `Found in: ${tables}\n${columnInfo(rep)}`;
      } else if (enums.size > 1) {
        const lines = Array.from(enums.entries()).map(([et, srcs]) => `  ${srcs.join(", ")}: ${enumValuesList(et)}`);
        if (plain.length > 0) lines.push(`  ${plain.join(", ")}: unconstrained`);
        info = `Found in: ${tables}\nAllowed values vary by table:\n${lines.join("\n")}`;
      }

      return { label: name, type: "property", detail, info, boost: -1 };
    });
  };

  return (context: CompletionContext): CompletionResult | Promise<CompletionResult | null> | null => {
    const textBefore = context.state.doc.sliceString(0, context.pos);

    // Inside `'…'`: only enum values for `<enum_col> = '<cursor>`. Append the
    // closing `'` ourselves unless one is already there; bail on mid-word
    // cursor (`'PEN|DING'`) so we don't splice into an existing word.
    if (isInsideString(context.state, context.pos)) {
      const enumColumn = matchEnumColumn(textBefore);
      const enumTypes = enumColumn ? columnEnumMap.get(enumColumn) : null;
      if (!enumTypes) return null;
      const nextChar = context.state.doc.sliceString(context.pos, context.pos + 1);
      if (/\w/.test(nextChar)) return null;
      const partial = context.matchBefore(/\w*/);
      const partialText = (partial?.text ?? "").toLowerCase();
      const suffix = nextChar === "'" ? "" : "'";
      const options = buildEnumOptions(enumTypes, partialText, (v) => `${v}${suffix}`);
      if (options.length === 0) return null;
      return {
        from: partial?.from ?? context.pos,
        options: sortByRelevance(options, partialText),
        validFor: /^\w*$/,
      };
    }

    const brace = context.matchBefore(/\{\w*/);
    if (brace) {
      const options = parameterCompletions(context.state.doc.toString(), brace.text.slice(1).toLowerCase());
      if (options.length === 0) return null;
      return { from: brace.from, options, validFor: /^\{\w*$/ };
    }

    const word = context.matchBefore(/\w*/);
    if (!word || (word.from === word.to && !context.explicit)) return null;
    const searchTerm = word.text.toLowerCase();

    const sqlCompletions = sqlSchemaCompletions(context);
    const keywordCompletions = sqlKeywordCompletions(context);
    const tableCompletions = generateTableCompletions(searchTerm);
    const columnCompletions = generateAllColumnCompletions(searchTerm);
    const sortedCustom = sortByRelevance(customCompletions(textBefore, searchTerm), searchTerm);

    // Strip table/column entries from the SQL-package completions; we already
    // emit our own richer versions above.
    const filterSchemaCompletions = (opts: readonly { label?: string }[]) =>
      opts.filter((opt) => {
        const label = opt.label?.toLowerCase() ?? "";
        return !(label in scopedSchemas) && !knownIds.has(label);
      });

    const buildResult = (
      schemaOpts: readonly { label?: string }[] | null,
      keywordOpts: readonly { label?: string }[] | null,
      validFor?: CompletionResult["validFor"]
    ): CompletionResult | null => {
      const allOptions = [
        ...tableCompletions,
        ...columnCompletions,
        ...sortedCustom.slice(0, 50),
        ...(keywordOpts ?? []),
        ...filterSchemaCompletions(schemaOpts ?? []),
      ];
      return allOptions.length > 0 ? { from: word.from, options: allOptions, validFor } : null;
    };

    const needsAwait = sqlCompletions instanceof Promise || keywordCompletions instanceof Promise;
    if (needsAwait) {
      return Promise.all([Promise.resolve(sqlCompletions), Promise.resolve(keywordCompletions)]).then(
        ([schema, keywords]) => buildResult(schema?.options ?? null, keywords?.options ?? null, schema?.validFor)
      );
    }
    return buildResult(sqlCompletions?.options ?? null, keywordCompletions?.options ?? null, sqlCompletions?.validFor);
  };
}

function computeKnownIdentifiers(schemas: Record<string, TableSchema>): Set<string> {
  const identifiers = new Set<string>();
  Object.entries(schemas).forEach(([tableName, { columns }]) => {
    identifiers.add(tableName.toLowerCase());
    columns.forEach((col) => identifiers.add(col.name.toLowerCase()));
  });
  return identifiers;
}

const sqlSyntaxHighlightStyle: CreateThemeOptions["styles"] = [
  // Keywords (SELECT, FROM, WHERE, etc.)
  { tag: t.keyword, color: "var(--sql-keyword)" },

  // Strings
  { tag: t.string, color: "var(--sql-string)" },
  { tag: t.special(t.string), color: "var(--sql-string)" },

  // Numbers
  { tag: t.number, color: "var(--sql-number)" },
  { tag: t.integer, color: "var(--sql-number)" },
  { tag: t.float, color: "var(--sql-number)" },

  // Comments
  { tag: t.comment, color: "var(--sql-comment)" },
  { tag: t.lineComment, color: "var(--sql-comment)" },
  { tag: t.blockComment, color: "var(--sql-comment)" },

  // Operators and punctuation
  { tag: t.operator, color: "var(--sql-text)" },
  { tag: t.punctuation, color: "var(--sql-text)" },
  { tag: t.separator, color: "var(--sql-text)" },
  { tag: t.bracket, color: "var(--sql-text)" },
  { tag: t.paren, color: "var(--sql-text)" },

  // Types
  { tag: t.typeName, color: "var(--sql-type)" },
  { tag: t.className, color: "var(--sql-type)" },

  // Special values
  { tag: t.bool, color: "var(--sql-constant)" },
  { tag: t.null, color: "var(--sql-constant)" },
  { tag: t.self, color: "var(--sql-constant)" },
];

export const theme = createTheme({
  theme: "dark",
  settings: defaultThemeSettings,
  styles: sqlSyntaxHighlightStyle,
});

// Editor base styles
const editorBaseStyles = {
  "&.cm-focused": {
    outline: "none !important",
  },
  "&": {
    fontSize: "0.875rem !important",
  },
  "&.cm-editor": {
    height: "100%",
    width: "100%",
    position: "relative",
  },
  ".cm-searchMatch": {
    backgroundColor: "oklch(from var(--color-primary) l c h / 0.3)",
    border: "1px solid var(--color-primary)",
    borderRadius: "3px",
  },
  ".cm-searchMatch-selected": {
    backgroundColor: "var(--color-primary)",
    color: "var(--color-primary-foreground)",
    fontWeight: "600",
  },
};

// Syntax highlighting styles for SQL identifiers
const syntaxHighlightStyles = {
  ".cm-content .cm-sql-function": {
    color: "var(--sql-function)",
  },
  ".cm-line .cm-sql-function": {
    color: "var(--sql-function)",
  },
  ".cm-content .cm-sql-known-identifier": {
    color: "var(--sql-identifier)",
  },
  ".cm-line .cm-sql-known-identifier": {
    color: "var(--sql-identifier)",
  },
  ".cm-content .cm-sql-unknown-identifier": {
    color: "var(--sql-text)",
  },
  ".cm-line .cm-sql-unknown-identifier": {
    color: "var(--sql-text)",
  },
};

// Autocomplete dropdown styles
const autocompleteStyles = {
  ".cm-tooltip.cm-tooltip-autocomplete": {
    background: "var(--color-background)",
    border: "1px solid var(--color-border)",
    borderRadius: "6px",
    boxShadow: "0 4px 12px rgba(0, 0, 0, 0.15)",
    // Note: don't use overflow:hidden here as it clips the info panel
  },
  ".cm-tooltip-autocomplete ul": {
    fontFamily: "'Monaco', 'Menlo', 'Ubuntu Mono', monospace",
    fontSize: "13px",
  },
  ".cm-tooltip-autocomplete ul li": {
    padding: "2px 6px !important",
    display: "flex",
    alignItems: "center",
    gap: "6px",
  },
  ".cm-tooltip-autocomplete ul li[aria-selected]": {
    background: "var(--color-surface-500)",
    color: "var(--color-foreground-50)",
  },
  ".cm-completionIcon": {
    width: "14px",
    height: "14px",
    padding: "0 !important",
    marginRight: "2px",
    opacity: "1",
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
  },
  ".cm-completionIcon-function": {
    color: "var(--sql-function)",
  },
  ".cm-completionIcon-function::after": {
    content: "'ƒ'",
    fontWeight: "600",
    fontSize: "13px",
  },
  ".cm-completionIcon-property": {
    color: "var(--sql-identifier)",
  },
  ".cm-completionIcon-property::after": {
    content: "'◇'",
    fontSize: "11px",
  },
  ".cm-completionIcon-keyword": {
    color: "var(--sql-keyword)",
  },
  ".cm-completionIcon-keyword::after": {
    content: "'⊞'",
    fontSize: "11px",
  },
  ".cm-completionIcon-enum": {
    color: "var(--sql-type)",
  },
  ".cm-completionIcon-enum::after": {
    content: "'◆'",
    fontSize: "11px",
  },
  ".cm-completionIcon-type": {
    color: "var(--sql-type)",
  },
  ".cm-completionIcon-type::after": {
    content: "'T'",
    fontWeight: "600",
    fontSize: "11px",
  },
  ".cm-completionIcon-variable": {
    color: "hsl(var(--primary))",
  },
  ".cm-completionIcon-variable::after": {
    content: "'{}'",
    fontSize: "10px",
    fontWeight: "600",
  },
  ".cm-completionLabel": {
    color: "var(--color-foreground)",
  },
  ".cm-completionMatchedText": {
    color: "var(--color-primary-text)",
    fontWeight: "600",
    textDecoration: "none",
  },
  ".cm-completionDetail": {
    color: "var(--color-muted-foreground)",
    fontStyle: "normal",
    marginLeft: "auto",
    fontSize: "11px",
  },
  ".cm-tooltip.cm-completionInfo": {
    background: "var(--color-background)",
    border: "1px solid var(--color-border)",
    borderRadius: "6px",
    padding: "6px 10px",
    maxWidth: "400px",
    fontSize: "12px",
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
    color: "var(--color-muted-foreground)",
    boxShadow: "0 4px 12px rgba(0, 0, 0, 0.15)",
    whiteSpace: "pre-wrap",
    lineHeight: "1.4",
  },
};

// Signature help tooltip styles
const signatureHelpStyles = {
  ".cm-tooltip .signature-help": {
    padding: "6px 10px",
    background: "var(--color-background)",
    border: "1px solid var(--color-border)",
    borderRadius: "6px",
    fontFamily: "'Monaco', 'Menlo', 'Ubuntu Mono', monospace",
    fontSize: "13px",
    maxWidth: "600px",
    boxShadow: "0 4px 12px rgba(0, 0, 0, 0.15)",
  },
  ".signature-help": {
    padding: "6px 10px !important",
    // The theme is declared dark, so CodeMirror's base tooltip text is white in light mode too.
    color: "var(--color-foreground)",
    background: "var(--color-background)",
    border: "1px solid var(--color-border)",
    borderRadius: "6px",
    fontFamily: "'Monaco', 'Menlo', 'Ubuntu Mono', monospace",
    fontSize: "13px",
    maxWidth: "600px",
    boxShadow: "0 4px 12px rgba(0, 0, 0, 0.15)",
  },
  ".signature-help .signature-function-name": {
    color: "var(--color-primary-text)",
    fontWeight: "600",
  },
  ".signature-help .signature-param": {
    color: "var(--color-foreground)",
  },
  ".signature-help .signature-param-current": {
    color: "var(--color-primary-text)",
    fontWeight: "700",
    background: "oklch(from var(--color-primary) l c h / 0.1)",
    padding: "1px 3px",
    borderRadius: "3px",
  },
  ".signature-help .signature-return-type": {
    color: "var(--color-muted-foreground)",
    fontSize: "12px",
    marginLeft: "6px",
  },
  ".signature-help .signature-description": {
    marginTop: "6px",
    paddingTop: "6px",
    borderTop: "1px solid var(--color-border)",
    color: "var(--color-muted-foreground)",
    fontSize: "12px",
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
  },
  ".signature-help .signature-param-details": {
    marginTop: "6px",
    paddingTop: "6px",
    borderTop: "1px solid var(--color-border)",
    fontSize: "12px",
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
  },
  ".signature-help .signature-param-type": {
    color: "var(--color-muted-foreground)",
    fontFamily: "'Monaco', 'Menlo', 'Ubuntu Mono', monospace",
    marginLeft: "4px",
  },
  ".signature-help .signature-param-details div": {
    marginTop: "3px",
    color: "var(--color-muted-foreground)",
  },
};

// Combined editor theme
const editorTheme = EditorView.theme({
  ...editorBaseStyles,
  ...syntaxHighlightStyles,
  ...autocompleteStyles,
  ...signatureHelpStyles,
});

// CodeMirror extension bundle for the SQL editor, optionally scoped by `config`.
export function createExtensions(config?: SQLSchemaConfig) {
  const scopedSchemas = resolveTableSchemas(config);
  const knownIdentifiers = computeKnownIdentifiers(scopedSchemas);
  const identifierHighlighter = createIdentifierHighlighter(knownIdentifiers);
  const completionSource = createScopedCompletionSource(scopedSchemas, knownIdentifiers);

  return [
    editorTheme,
    tooltips({
      parent: typeof document !== "undefined" ? document.body : undefined,
    }),
    search(),
    highlightSelectionMatches(),
    EditorView.lineWrapping,
    sql({
      dialect: ClickHouseDialect,
      upperCaseKeywords: true,
    }),
    Prec.highest(identifierHighlighter),
    autocompletion({
      override: [completionSource],
    }),
    ...signatureHelp,
    Prec.highest(
      keymap.of([
        ...completionKeymap,
        {
          key: "Mod-Enter",
          run: () => true,
        },
      ])
    ),
  ];
}

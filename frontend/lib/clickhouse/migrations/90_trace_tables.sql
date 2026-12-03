-- Per-trace storage for trace reads (LAM-2620).
--
-- Signals, the trace view and the agent read one trace at a time. On `spans` /
-- `unique_content` such a read selected one granule in every part of the table,
-- because trace ids are random and the sparse primary index cannot prove a
-- trace absent from a part, and content was rebuilt one hash at a time through
-- dictionaries. These tables are all keyed `(project_id, trace_id, ...)`,
-- partitioned by month on `start_time`, and carry a bloom filter on
-- `trace_id`, so a read bounded by the trace's time window touches only the
-- parts that hold the trace. Readers assemble rows in code (no dictionaries).
--
-- Written in parallel with `spans` / `unique_content` while
-- `TRACE_TABLES_WRITE_ENABLED` is on; nothing reads them through the SQL views
-- yet. Every table is a ReplacingMergeTree deduplicated by key, so a
-- redelivered batch is harmless; trace-scoped reads use FINAL.

-- Replaces `spans`. Differences: one `span_type` enum (no `span_kind` copy),
-- `status` enum, `tags` under the name users see, no per-span trace metadata
-- (`trace_metadata`, `trace_type`, `user_id`), `path` / `ids_path` as arrays,
-- the attributes hot readers need promoted to columns, unsigned token counts,
-- and a projection defined from the final column list.
CREATE TABLE IF NOT EXISTS trace_spans
(
    project_id UUID,
    trace_id UUID,
    span_id UUID,
    parent_span_id UUID,
    start_time DateTime64(9, 'UTC'),
    end_time DateTime64(9, 'UTC'),
    name String,
    span_type Enum8('DEFAULT' = 0, 'LLM' = 1, 'PIPELINE' = 2, 'EXECUTOR' = 3, 'EVALUATOR' = 4,
                    'EVALUATION' = 5, 'TOOL' = 6, 'HUMAN_EVALUATOR' = 7, 'CACHED' = 8),
    status Enum8('success' = 0, 'error' = 1) DEFAULT 'success',
    session_id String,

    request_model LowCardinality(String),
    response_model LowCardinality(String),
    model LowCardinality(String) DEFAULT if(response_model != '', response_model, request_model),
    provider LowCardinality(String),
    input_tokens UInt64,
    output_tokens UInt64,
    total_tokens UInt64,
    cache_read_input_tokens UInt64,
    cache_creation_input_tokens UInt64,
    reasoning_tokens UInt64,
    input_cost Float64,
    output_cost Float64,
    total_cost Float64,

    -- Copied from attributes at ingest, so hot reads never select `attributes`.
    path Array(String),
    ids_path Array(UUID),
    tags Array(LowCardinality(String)),
    prompt_hash String,
    agent_hash String,
    has_browser_session Bool,
    tool_name String,
    tool_call_id String,
    has_exception Bool,
    finish_reason LowCardinality(String),

    attributes String CODEC(ZSTD(3)),
    events Array(Tuple(timestamp Int64, name String, attributes String)) CODEC(ZSTD(3)),

    -- LLM content: full ordered hash lists into `trace_content`.
    input_message_hashes Array(FixedString(32)) CODEC(ZSTD(3)),
    -- Role per input hash (`prompt_hash::Role`); empty = unknown, read the whole input.
    input_message_roles Array(Enum8('other' = 0, 'system' = 1, 'user' = 2, 'assistant' = 3, 'tool' = 4)) CODEC(ZSTD(3)),
    output_message_hashes Array(FixedString(32)) CODEC(ZSTD(3)),
    input_new_message_indices Array(UInt16) CODEC(ZSTD(3)),
    output_new_message_indices Array(UInt16) CODEC(ZSTD(3)),
    tool_definitions_hash FixedString(32),
    -- hash -> earlier trace of the same session whose `trace_content` row holds it.
    foreign_refs Map(FixedString(32), UUID),

    -- Non-LLM payloads inline; over the large-payload threshold this is a
    -- preview and the full value is a `spans_large_io` row.
    input String CODEC(ZSTD(3)),
    output String CODEC(ZSTD(3)),
    input_offloaded Bool,
    output_offloaded Bool,
    input_masks Array(Tuple(start UInt32, end UInt32, label String)) CODEC(ZSTD(3)),
    output_masks Array(Tuple(start UInt32, end UInt32, label String)) CODEC(ZSTD(3)),
    pii_checked Bool DEFAULT false,

    size_bytes UInt64,
    original_size_bytes UInt64,
    -- Ingest time; also the replacing version.
    created_at DateTime64(9, 'UTC') DEFAULT now64(9),

    INDEX idx_trace trace_id TYPE bloom_filter GRANULARITY 1,
    INDEX idx_session session_id TYPE bloom_filter GRANULARITY 4,
    -- Time-window analytics without payloads (customer SQL, billing usage,
    -- evaluation views).
    PROJECTION by_time
    (
        SELECT
            project_id, trace_id, span_id, parent_span_id, start_time, end_time, name,
            span_type, status, session_id, request_model, response_model, model, provider,
            input_tokens, output_tokens, total_tokens, cache_read_input_tokens,
            cache_creation_input_tokens, reasoning_tokens, input_cost, output_cost, total_cost,
            path, ids_path, tags, prompt_hash, agent_hash, has_browser_session, tool_name,
            tool_call_id, has_exception, finish_reason, attributes, events, size_bytes,
            original_size_bytes, created_at
        ORDER BY (project_id, start_time, trace_id, span_id)
    )
)
ENGINE = ReplacingMergeTree(created_at)
PARTITION BY toYYYYMM(start_time)
ORDER BY (project_id, trace_id, start_time, span_id)
-- A projection on a ReplacingMergeTree needs `rebuild`: merges that drop rows
-- rebuild it.
SETTINGS deduplicate_merge_projection_mode = 'rebuild';

-- Replaces `unique_content`. One row per message (or tool-definitions blob)
-- per owner trace: the trace that first wrote it. A later trace of the same
-- session that sends the same message references this row through its span's
-- `foreign_refs` instead of storing a copy. `start_time` is the writing span's,
-- for the partition only.
CREATE TABLE IF NOT EXISTS trace_content
(
    project_id UUID,
    trace_id UUID,
    content_hash FixedString(32),
    start_time DateTime64(9, 'UTC'),
    content String CODEC(ZSTD(3)),
    content_masks Array(Tuple(start UInt32, end UInt32, label String)) CODEC(ZSTD(3)),
    pii_checked Bool DEFAULT false,
    -- 0 = plain JSON of one message. Reserved for tool-payload and image dedup.
    encoding UInt8 DEFAULT 0,
    INDEX idx_trace trace_id TYPE bloom_filter GRANULARITY 1
)
ENGINE = ReplacingMergeTree
PARTITION BY toYYYYMM(start_time)
ORDER BY (project_id, trace_id, content_hash)
SETTINGS index_granularity_bytes = 2097152;

-- Role per entry of `input_message_hashes`, so readers can slice an LLM input
-- (system prompt, the step since the last assistant message) without reading
-- content. Empty for rows written before it, and for inputs that aren't a
-- deduplicated message array: readers then use the whole input.
ALTER TABLE spans ADD COLUMN IF NOT EXISTS input_message_roles
    Array(Enum8('other' = 0, 'system' = 1, 'user' = 2, 'assistant' = 3, 'tool' = 4)) CODEC(ZSTD(3))
    AFTER input_message_hashes;

-- One row per granule here, so without it a trace-scoped lookup reads one
-- multi-KiB payload granule in every part. Applies to new parts only.
ALTER TABLE spans_large_io ADD INDEX IF NOT EXISTS idx_trace trace_id TYPE bloom_filter GRANULARITY 1;

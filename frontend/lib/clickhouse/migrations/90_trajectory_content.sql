-- Trajectory reads (LAM-2651).
--
-- Promoted span columns. Readers that walk a trace's structure (Signals) need
-- a handful of attributes. Extracting them from the `attributes` JSON on every
-- read, through the `spans_v1` view, cost several times the read itself.
-- MATERIALIZED, so they are retroactive with no backfill: old parts compute
-- the expression on read, new parts store it at insert, and
-- `MATERIALIZE COLUMN` can store it for old parts later. Not part of
-- `SELECT *` and not exposed in the `spans_v*` views or the SQL editor yet.
-- `input_message_roles` is the exception: the app-server fills it, aligned
-- with `input_message_hashes`, and spans written before it are empty.
--
-- `simpleJSON*` skips parsing the whole object, which matters because old
-- parts evaluate these on every read. It relies on `attributes` being compact
-- serde_json output (no whitespace outside strings, keys not \u-escaped), and
-- it matches the first `"key":` at any depth, so a nested object carrying one
-- of these keys before the top-level one would be read instead. Arrays have no
-- `simpleJSON` extractor: `simpleJSONExtractRaw` cuts out the value and
-- `JSONExtract` parses only that.
ALTER TABLE spans
    ADD COLUMN IF NOT EXISTS span_path Array(String)
        MATERIALIZED JSONExtract(simpleJSONExtractRaw(attributes, 'lmnr.span.path'), 'Array(String)'),
    ADD COLUMN IF NOT EXISTS span_ids_path Array(UUID)
        MATERIALIZED arrayMap(
            x -> toUUIDOrZero(x),
            JSONExtract(simpleJSONExtractRaw(attributes, 'lmnr.span.ids_path'), 'Array(String)')
        ),
    ADD COLUMN IF NOT EXISTS prompt_hash String
        MATERIALIZED simpleJSONExtractString(attributes, 'lmnr.span.prompt_hash'),
    ADD COLUMN IF NOT EXISTS agent_hash String
        MATERIALIZED simpleJSONExtractString(attributes, 'lmnr.span.agent_hash'),
    -- The agent a span runs in: its prompt plus the name path of its parent,
    -- as the last 6 hex digits of their hash, like span short ids. 24 bits is
    -- plenty within a trace or session but collides across a whole project's
    -- agents. Empty for spans without a prompt hash: six zero bytes, which
    -- `= ''` and `empty()` match but raw output formats print.
    ADD COLUMN IF NOT EXISTS agent_scope FixedString(6)
        MATERIALIZED toFixedString(if(
            simpleJSONExtractString(attributes, 'lmnr.span.prompt_hash') = '',
            '',
            right(lower(hex(cityHash64(
                simpleJSONExtractString(attributes, 'lmnr.span.prompt_hash'),
                arrayPopBack(JSONExtract(simpleJSONExtractRaw(attributes, 'lmnr.span.path'), 'Array(String)'))
            ))), 6)
        ), 6),
    ADD COLUMN IF NOT EXISTS finish_reason LowCardinality(String)
        MATERIALIZED coalesce(
            nullIf(simpleJSONExtractString(attributes, 'ai.response.finishReason'), ''),
            nullIf(simpleJSONExtractString(attributes, 'gen_ai.response.finish_reason'), ''),
            JSONExtract(simpleJSONExtractRaw(attributes, 'gen_ai.response.finish_reasons'), 'Array(String)')[1]
        ),
    -- `tupleElement`, not `e.name`: merges and mutations compute this for
    -- parts written before the column and cannot resolve a lambda's tuple
    -- field, so every merge of an old part would fail. Not `events.name`
    -- either: an INSERT that omits `events` then fails (CH 26.5).
    ADD COLUMN IF NOT EXISTS has_exception Bool
        MATERIALIZED arrayExists(e -> tupleElement(e, 'name') = 'exception', events),
    -- Vercel's `ai.toolCall.name` becomes the span name at ingest.
    ADD COLUMN IF NOT EXISTS tool_name String
        MATERIALIZED if(
            span_type = 6,
            if(
                simpleJSONExtractString(attributes, 'gen_ai.tool.name') != '',
                simpleJSONExtractString(attributes, 'gen_ai.tool.name'),
                name
            ),
            ''
        ),
    ADD COLUMN IF NOT EXISTS tool_call_id String
        MATERIALIZED if(
            span_type = 6,
            if(
                simpleJSONExtractString(attributes, 'gen_ai.tool.call.id') != '',
                simpleJSONExtractString(attributes, 'gen_ai.tool.call.id'),
                simpleJSONExtractString(attributes, 'ai.toolCall.id')
            ),
            ''
        ),
    ADD COLUMN IF NOT EXISTS input_message_roles
        Array(Enum8('other' = 0, 'system' = 1, 'user' = 2, 'assistant' = 3, 'tool' = 4)) DEFAULT [];

-- Every message, output and tool-definitions blob of a conversation, once,
-- with where it first appeared. The conversation is the session when the span
-- has one, else the trace: the same group as `unique_content`, and written
-- from the same rows, so it inherits that table's `s2:` dedup and PII masks.
-- A trajectory read is one key range: `session_id` is the session, or the
-- trace id as a string.
--
-- Earliest wins: `ver` falls as `start_time` grows, so FINAL keeps the first
-- occurrence when a message is written again after its Redis key expired.
-- `is_deleted` lets a later cleanup drop rows through the engine. Partitions
-- are for retention and partition-level deletes only, reads do not rely on
-- them. Granules are 2 MiB like `unique_content`.
--
-- Written only when the app-server runs with TRAJECTORY_CONTENT_WRITE_ENABLED.
CREATE TABLE IF NOT EXISTS trajectory_content
(
    project_id UUID,
    session_id String,
    content_hash FixedString(32),
    content String CODEC(ZSTD(3)),
    content_masks Array(Tuple(start UInt32, end UInt32, label String)) CODEC(ZSTD(3)),
    pii_checked Bool DEFAULT false,
    start_time DateTime64(9, 'UTC'),
    trace_id UUID,
    span_id UUID,
    position UInt32,
    is_output Bool,
    role Enum8('other' = 0, 'system' = 1, 'user' = 2, 'assistant' = 3, 'tool' = 4, 'tool_definitions' = 5),
    ver UInt64 MATERIALIZED 18446744073709551615 - toUInt64(toUnixTimestamp64Nano(start_time)),
    is_deleted UInt8 DEFAULT 0,
    inserted_at DateTime64(9, 'UTC') DEFAULT now64(9),
    INDEX trajectory_content_session_id_idx session_id TYPE bloom_filter GRANULARITY 1
)
ENGINE = ReplacingMergeTree(ver, is_deleted)
PARTITION BY toYYYYMM(start_time)
ORDER BY (project_id, session_id, content_hash)
SETTINGS index_granularity = 8192, index_granularity_bytes = 2097152;

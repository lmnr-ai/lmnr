-- `signal_trajectory_v0`: one trace as Signals reads it, in one query (LAM-2620).
--
-- One row per LLM, CACHED and TOOL span of the trace, with content already
-- resolved from `trace_content`:
-- - `output`: every LLM output, rebuilt like `spans_v0`; TOOL rows keep their
--   inline payload (the stored preview when offloaded).
-- - `input`: TOOL rows keep their inline payload. An LLM row carries its full
--   input only when it opens a conversation (earliest span per
--   `(prompt_hash, trace_input_opening)`) or is the first span of its
--   `prompt_hash` (where Signals reads the system prompt). `input_included`
--   says which rows carry it; the rest come back as ''.
--
-- What it doesn't return: DEFAULT-class spans (Signals reads the ones its keep
-- rules name separately), `attributes`, and any event of a span without an
-- exception.
--
-- The conversation key is a pure function of the span's own input
-- (`input_message_roles`), so arrival order and Redis never change which span
-- opens a conversation. A row without roles (older producer, input not a
-- message array) opens its own conversation: always correct, just more
-- content read.
--
-- No FINAL: a redelivered span is collapsed by `LIMIT 1 BY span_id` on the
-- newest `created_at`, so the window ranks see each span once and the
-- `by_time` projection rules stay untouched. Rows come back as stored (no
-- access policy): system readers only.
--
-- The window comes from `traces_agg` (padded 1 minute, unbounded when the
-- trace has no row yet) and drives partition pruning plus the `trace_id`
-- bloom filter. Content goes through `trace_content_dict` (DIRECT, keyed by
-- the table's primary key, created in frontend/instrumentation.ts); its
-- tuple-IN lookups are pruned by the same bloom filter.

-- '[' + each hash's stored JSON (or `null`) + ']', with the owner trace from
-- `foreign_refs` when an earlier trace of the session stored the message.
CREATE FUNCTION IF NOT EXISTS trace_content_array AS (project, trace, refs, hashes) ->
    '[' || arrayStringConcat(
        arrayMap(
            h -> dictGetOrDefault(
                'trace_content_dict',
                'content',
                tuple(project, if(mapContains(refs, h), refs[h], trace), h),
                'null'
            ),
            hashes
        ),
        ','
    ) || ']';

-- The non-system hashes before the first assistant message: the user task a
-- conversation starts from. Every call of an agent loop shares it; a dynamic
-- system prompt does not change it.
CREATE FUNCTION IF NOT EXISTS trace_input_opening AS (hashes, roles) ->
    arrayFilter(
        (h, r) -> r != 'system',
        arraySlice(
            hashes,
            1,
            if(arrayFirstIndex(r -> r = 'assistant', roles) = 0,
               toInt64(length(hashes)),
               toInt64(arrayFirstIndex(r -> r = 'assistant', roles)) - 1)
        ),
        arraySlice(
            roles,
            1,
            if(arrayFirstIndex(r -> r = 'assistant', roles) = 0,
               toInt64(length(roles)),
               toInt64(arrayFirstIndex(r -> r = 'assistant', roles)) - 1)
        )
    );

DROP VIEW IF EXISTS signal_trajectory_v0;
CREATE VIEW IF NOT EXISTS signal_trajectory_v0 SQL SECURITY INVOKER AS
    WITH (
        SELECT if(
            count() = 0,
            (toDateTime64(0, 9, 'UTC'), toDateTime64('2262-01-01 00:00:00', 9, 'UTC')),
            (min(start_time) - INTERVAL 1 MINUTE, max(end_time) + INTERVAL 1 MINUTE)
        )
        FROM traces_agg
        WHERE project_id = {project_id:UUID} AND id = {trace_id:UUID}
    ) AS trace_window
    SELECT
        span_id, parent_span_id, name, span_type, status, start_time, end_time, session_id,
        request_model, response_model, model, provider,
        input_tokens, output_tokens, total_tokens,
        cache_read_input_tokens, cache_creation_input_tokens, reasoning_tokens,
        input_cost, output_cost, total_cost,
        path, ids_path, tags, prompt_hash, agent_hash, has_browser_session,
        tool_name, tool_call_id, has_exception, finish_reason,
        if(has_exception, events, CAST([], 'Array(Tuple(timestamp Int64, name String, attributes String))')) AS events,
        input_message_hashes, input_message_roles, output_message_hashes,
        tool_definitions_hash, foreign_refs, input_offloaded, output_offloaded,
        multiIf(
            NOT is_llm, spans.input,
            NOT input_included, '',
            notEmpty(input_message_hashes),
            trace_content_array(project_id, trace_id, foreign_refs, input_message_hashes),
            spans.input
        ) AS input,
        if(
            is_llm AND notEmpty(output_message_hashes),
            trace_content_array(project_id, trace_id, foreign_refs, output_message_hashes),
            spans.output
        ) AS output,
        (NOT is_llm OR conversation_rank = 1 OR prompt_rank = 1) AS input_included
    FROM (
        SELECT
            *,
            span_type IN ('LLM', 'CACHED') AS is_llm,
            row_number() OVER (
                PARTITION BY
                    is_llm,
                    prompt_hash,
                    if(empty(input_message_roles),
                       sipHash128(span_id),
                       sipHash128(trace_input_opening(input_message_hashes, input_message_roles)))
                ORDER BY start_time, span_id
            ) AS conversation_rank,
            row_number() OVER (PARTITION BY is_llm, prompt_hash ORDER BY start_time, span_id) AS prompt_rank
        FROM (
            SELECT *
            FROM trace_spans
            WHERE project_id = {project_id:UUID}
                AND trace_id = {trace_id:UUID}
                AND start_time BETWEEN trace_window.1 AND trace_window.2
                AND span_type IN ('LLM', 'CACHED', 'TOOL')
            ORDER BY span_id, created_at DESC
            LIMIT 1 BY span_id
        )
    ) AS spans
    ORDER BY start_time, span_id;

-- Trajectory read for Signals (LAM-2651): the conversation a trace belongs
-- to, in one query.
--
-- The trace's conversation is its session (`traces_static.session_id`) plus
-- its own trace-id group, which holds what it wrote before the session was
-- known. Content is read up to 5 minutes past the trace's end, so a trace in
-- the middle of a session does not see later turns; with no `traces_agg` row
-- yet there is no cutoff. Each hash is returned once, from its earliest
-- occurrence: `s2:` keys are per group, so a message written before and after
-- the session was known is stored under both groups. Each content row is joined
-- to the span it first appeared in when that span belongs to this trace.
-- Content first seen in another trace of the session has empty span columns
-- (`span_type` 0, `span_name` ''), not NULL. The `spans` subquery needs its
-- own `trace_id` filter because ClickHouse does not push join keys into the
-- right-hand side.
--
-- Fallback, to be dropped once `trajectory_content` covers retention: every
-- message, output and tool-definitions hash the trace's own spans reference
-- that `stored` does not return is rebuilt from the spans and read through the
-- `spans_v1` dictionary chain. That covers traces written before (or without)
-- TRAJECTORY_CONTENT_WRITE_ENABLED and the window after it is turned on, when
-- `s2:` keys still suppress writes. It sees only this trace's spans, which for
-- an LLM conversation carry its whole history. `spans` stores no output roles,
-- and input roles only where `input_message_roles` was written; any other
-- message's role is its own top-level `role`, folded like
-- `prompt_hash::normalize_role`. `if`, not `coalesce`/`ifNull`: only `if`
-- skips the legacy dictionary lookup for hashes `unique_content` has
-- (`dedup-search.md`).
--
-- Returns raw content and its PII masks with no policy applied, so it is for
-- system reads only and stays out of the SQL editor. Callers should set
-- `use_skip_indexes_if_final = 1` for the `session_id` bloom filter.
CREATE VIEW IF NOT EXISTS signal_trajectory_v0 AS
WITH
    stored AS (
        SELECT
            session_id,
            content_hash,
            content,
            content_masks,
            pii_checked,
            role,
            is_output,
            position,
            start_time,
            trace_id,
            span_id
        FROM trajectory_content FINAL
        WHERE project_id = {project_id:UUID}
            AND session_id IN (
                (
                    SELECT ifNull(any(session_id), '')
                    FROM traces_static
                    WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
                ),
                toString({trace_id:UUID})
            )
            AND ifNull(
                start_time <= (
                    SELECT maxOrNull(end_time) + INTERVAL 5 MINUTE
                    FROM traces_agg
                    WHERE project_id = {project_id:UUID} AND id = {trace_id:UUID}
                ),
                true
            )
        ORDER BY start_time, is_output, position
        LIMIT 1 BY content_hash
    ),
    -- Earliest occurrence of every hash the trace's spans reference, keyed by
    -- each span's own group, as the writer would have stored it.
    referenced AS (
        SELECT
            group_id AS session_id,
            item.1 AS content_hash,
            item.4 AS role,
            item.3 AS is_output,
            item.2 AS position,
            start_time,
            trace_id,
            span_id
        FROM
        (
            SELECT
                if(session_id != '', session_id, toString(trace_id)) AS group_id,
                start_time,
                trace_id,
                span_id,
                arrayJoin(arrayConcat(
                    arrayMap(
                        i -> (
                            input_message_hashes[i],
                            toUInt32(i - 1),
                            false,
                            if(
                                length(input_message_roles) = length(input_message_hashes),
                                toString(input_message_roles[i]),
                                ''
                            )
                        ),
                        arrayEnumerate(input_message_hashes)
                    ),
                    arrayMap(
                        i -> (output_message_hashes[i], toUInt32(i - 1), true, ''),
                        arrayEnumerate(output_message_hashes)
                    ),
                    if(
                        tool_definitions_hash != toFixedString(repeat(char(0), 32), 32),
                        [(tool_definitions_hash, toUInt32(0), false, 'tool_definitions')],
                        []
                    )
                )) AS item
            FROM spans
            WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
        )
        ORDER BY start_time, is_output, position
        LIMIT 1 BY content_hash
    )
SELECT
    c.session_id AS session_id,
    c.content_hash AS content_hash,
    c.content AS content,
    c.content_masks AS content_masks,
    c.pii_checked AS pii_checked,
    c.role AS role,
    c.is_output AS is_output,
    c.position AS position,
    c.start_time AS start_time,
    c.trace_id AS trace_id,
    c.span_id AS span_id,
    s.name AS span_name,
    s.span_type AS span_type,
    s.parent_span_id AS parent_span_id,
    s.start_time AS span_start_time,
    s.end_time AS span_end_time,
    s.model AS model,
    s.input_tokens AS input_tokens,
    s.output_tokens AS output_tokens,
    s.span_path AS span_path,
    s.agent_scope AS agent_scope,
    s.prompt_hash AS prompt_hash,
    s.finish_reason AS finish_reason
FROM
(
    SELECT * FROM stored
    UNION ALL
    SELECT
        session_id,
        content_hash,
        if(
            isNull(dictGetOrNull('unique_content_dict', 'content', tuple({project_id:UUID}, session_id, content_hash))),
            dictGetOrDefault('deduped_content_dict', 'content', tuple({project_id:UUID}, content_hash), 'null'),
            dictGetOrDefault('unique_content_dict', 'content', tuple({project_id:UUID}, session_id, content_hash), 'null')
        ) AS content,
        CAST(
            dictGetOrDefault(
                'unique_content_dict', 'content_masks', tuple({project_id:UUID}, session_id, content_hash),
                CAST([], 'Array(Tuple(UInt32, UInt32, String))')
            ),
            'Array(Tuple(start UInt32, end UInt32, label String))'
        ) AS content_masks,
        dictGetOrDefault('unique_content_dict', 'pii_checked', tuple({project_id:UUID}, session_id, content_hash), false) AS pii_checked,
        CAST(
            if(
                role != '',
                role,
                transform(
                    lower(JSONExtractString(content, 'role')),
                    ['user', 'human', 'assistant', 'ai', 'model', 'chatbot', 'agent', 'bot',
                        'system', 'developer', 'tool', 'function', 'ipython'],
                    ['user', 'user', 'assistant', 'assistant', 'assistant', 'assistant', 'assistant',
                        'assistant', 'system', 'system', 'tool', 'tool', 'tool'],
                    'other'
                )
            ),
            'Enum8(\'other\' = 0, \'system\' = 1, \'user\' = 2, \'assistant\' = 3, \'tool\' = 4, \'tool_definitions\' = 5)') AS role,
        is_output,
        position,
        start_time,
        trace_id,
        span_id
    FROM referenced
    WHERE content_hash NOT IN (SELECT content_hash FROM stored)
) AS c
LEFT JOIN
(
    SELECT
        span_id,
        name,
        span_type,
        parent_span_id,
        start_time,
        end_time,
        model,
        input_tokens,
        output_tokens,
        span_path,
        agent_scope,
        prompt_hash,
        finish_reason
    FROM spans
    WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
) AS s ON c.span_id = s.span_id;

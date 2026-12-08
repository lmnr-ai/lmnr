-- Trajectory read for Signals (LAM-2651): the conversation a trace belongs
-- to, in one query.
--
-- The trace's conversation is every group its own spans store content under:
-- each span's session, else the trace id (a trace can mix sessionless spans
-- with session spans, or span several sessions). Both the groups and the time
-- cutoff come from the trace's `spans`, which are keyed by trace, so there is
-- no lookup that fans out over every `traces_static` / `traces_agg` partition.
-- Content is read up to 5 minutes past the trace's last span end, so a trace
-- in the middle of a session does not see later turns.
--
-- Each hash is returned once. `s2:` keys are per group, so the same message
-- can be stored under several groups; readers key content by hash alone, and
-- `session_id` is the group of the copy the content was read from. The origin
-- columns (`start_time`, `span_id`, `position`, ...) are the earliest
-- occurrence across the stored rows and the trace's own spans: the writer
-- records the first span *ingested*, and a nested LLM span ends, and so lands,
-- before the span wrapping it. Output occurrences count from their span's
-- end; stored outputs of other traces written before the writer did so keep
-- their span's start. Content first seen in another trace of the session has empty span
-- columns (`span_type` 0, `span_name` ''), not NULL. The `spans` subqueries
-- need their own `trace_id` filter because ClickHouse does not push join keys
-- into the right-hand side.
--
-- Fallback, to be dropped once `trajectory_content` covers retention: every
-- message, output and tool-definitions hash the trace's own spans reference
-- that no stored row returns is read through the `spans_v1` dictionary chain,
-- from the group of its earliest occurrence. That covers traces written before
-- (or without) TRAJECTORY_CONTENT_WRITE_ENABLED and the window after it is
-- turned on, when `s2:` keys still suppress writes. It sees only this trace's
-- spans, which for an LLM conversation carry its whole history. `if`, not
-- `coalesce`/`ifNull`: only `if` skips the legacy dictionary lookup for hashes
-- `unique_content` has (`dedup-search.md`).
--
-- Roles: a stored row keeps the writer's role, and an input occurrence the
-- role in `spans.input_message_roles`. Anything else, or `other`, is
-- classified from the message itself like `prompt_hash::message_role`: its
-- `role`, else the role inside an OpenAI choice `message` or a Gemini
-- candidate `content`, aliases folded, and an output that is still `other` is
-- the assistant's. That also fixes rows written before the writer did this.
--
-- Returns raw content and its PII masks with no policy applied, so it is for
-- system reads only and stays out of the SQL editor. Callers should set
-- `use_skip_indexes_if_final = 1` for the `session_id` bloom filter.
CREATE VIEW IF NOT EXISTS signal_trajectory_v0 AS
WITH
    trace_groups AS (
        SELECT DISTINCT if(session_id != '', session_id, toString(trace_id)) AS group_id
        FROM spans
        WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
    ),
    -- An output written before the writer timed outputs by their span's end
    -- carries the span's start; this trace's own outputs are re-timed from the
    -- span so they compare with `referenced` on one clock.
    stored AS (
        SELECT
            t.content_hash AS content_hash,
            t.session_id AS session_id,
            t.content AS content,
            t.content_masks AS content_masks,
            t.pii_checked AS pii_checked,
            toString(t.role) AS role,
            t.is_output AS is_output,
            t.position AS position,
            if(
                t.is_output AND t.trace_id = {trace_id:UUID} AND e.in_trace,
                e.end_time,
                t.start_time
            ) AS start_time,
            t.trace_id AS trace_id,
            t.span_id AS span_id,
            true AS is_stored
        FROM trajectory_content AS t FINAL
        LEFT JOIN
        (
            -- `in_trace`, not a `span_id` compare: an unmatched row has the
            -- nil `span_id`, which a malformed exporter can also send.
            SELECT span_id, end_time, true AS in_trace
            FROM spans
            WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
        ) AS e ON t.span_id = e.span_id
        WHERE t.project_id = {project_id:UUID}
            AND t.session_id IN (SELECT group_id FROM trace_groups)
            AND t.start_time <= (
                SELECT max(end_time) + INTERVAL 5 MINUTE
                FROM spans
                WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
            )
    ),
    -- Every hash the trace's spans reference, keyed by each span's own group,
    -- as the writer would have stored it.
    referenced AS (
        SELECT
            item.1 AS content_hash,
            group_id AS session_id,
            '' AS content,
            CAST([], 'Array(Tuple(start UInt32, end UInt32, label String))') AS content_masks,
            false AS pii_checked,
            item.4 AS role,
            item.3 AS is_output,
            item.2 AS position,
            if(item.3, end_time, start_time) AS start_time,
            trace_id,
            span_id,
            false AS is_stored
        FROM
        (
            SELECT
                if(session_id != '', session_id, toString(trace_id)) AS group_id,
                start_time,
                end_time,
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
    ),
    -- One row per hash: the earliest stored copy's content (`kept`) and the
    -- earliest occurrence overall (`origin`). GROUP BY rather than a sort:
    -- a long trace references millions of hashes.
    merged AS (
        SELECT
            content_hash,
            max(is_stored) AS has_stored,
            argMinIf(
                tuple(session_id, content, content_masks, pii_checked, role, is_output),
                tuple(start_time, is_output, position),
                is_stored
            ) AS kept,
            argMin(
                tuple(session_id, role, is_output, position, start_time, trace_id, span_id),
                tuple(start_time, is_output, position)
            ) AS origin
        FROM
        (
            SELECT * FROM stored
            UNION ALL
            SELECT * FROM referenced
        )
        GROUP BY content_hash
    ),
    resolved AS (
        SELECT
            content_hash,
            if(has_stored, kept.1, origin.1) AS session_id,
            if(
                has_stored,
                kept.2,
                if(
                    isNull(dictGetOrNull('unique_content_dict', 'content', tuple({project_id:UUID}, origin.1, content_hash))),
                    dictGetOrDefault('deduped_content_dict', 'content', tuple({project_id:UUID}, content_hash), 'null'),
                    dictGetOrDefault('unique_content_dict', 'content', tuple({project_id:UUID}, origin.1, content_hash), 'null')
                )
            ) AS content,
            if(
                has_stored,
                kept.3,
                CAST(
                    dictGetOrDefault(
                        'unique_content_dict', 'content_masks', tuple({project_id:UUID}, origin.1, content_hash),
                        CAST([], 'Array(Tuple(UInt32, UInt32, String))')
                    ),
                    'Array(Tuple(start UInt32, end UInt32, label String))'
                )
            ) AS content_masks,
            if(
                has_stored,
                kept.4,
                dictGetOrDefault('unique_content_dict', 'pii_checked', tuple({project_id:UUID}, origin.1, content_hash), false)
            ) AS pii_checked,
            if(has_stored, kept.5, origin.2) AS known_role,
            if(has_stored, kept.6, origin.3) AS role_is_output,
            origin.3 AS is_output,
            origin.4 AS position,
            origin.5 AS start_time,
            origin.6 AS trace_id,
            origin.7 AS span_id
        FROM merged
    )
SELECT
    c.session_id AS session_id,
    c.content_hash AS content_hash,
    c.content AS content,
    c.content_masks AS content_masks,
    c.pii_checked AS pii_checked,
    CAST(
        -- `multiIf` short-circuits, so only rows without a known role pay for
        -- parsing their content.
        multiIf(
            c.known_role NOT IN ('', 'other'), c.known_role,
            (transform(
                lower(multiIf(
                    JSONExtractString(c.content, 'role') != '', JSONExtractString(c.content, 'role'),
                    JSONExtractString(c.content, 'message', 'role') != '', JSONExtractString(c.content, 'message', 'role'),
                    JSONExtractString(c.content, 'content', 'role')
                )),
                ['user', 'human', 'assistant', 'ai', 'model', 'chatbot', 'agent', 'bot',
                    'system', 'developer', 'tool', 'function', 'ipython', 'toolresult'],
                ['user', 'user', 'assistant', 'assistant', 'assistant', 'assistant', 'assistant',
                    'assistant', 'system', 'system', 'tool', 'tool', 'tool', 'tool'],
                'other'
            ) AS role_from_content) != 'other', role_from_content,
            c.role_is_output, 'assistant',
            'other'
        ),
        'Enum8(\'other\' = 0, \'system\' = 1, \'user\' = 2, \'assistant\' = 3, \'tool\' = 4, \'tool_definitions\' = 5)'
    ) AS role,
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
    s.span_ids_path AS span_ids_path,
    s.agent_scope AS agent_scope,
    s.prompt_hash AS prompt_hash,
    s.finish_reason AS finish_reason
FROM resolved AS c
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
        span_ids_path,
        agent_scope,
        prompt_hash,
        finish_reason
    FROM spans
    WHERE project_id = {project_id:UUID} AND trace_id = {trace_id:UUID}
) AS s ON c.span_id = s.span_id;

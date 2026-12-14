-- Migration 95's views, with the start-time bounds matching a call by its
-- whole [start, end] span: an output-only call dates its message at the end,
-- which a bound on the call's start alone could miss.
-- `trajectory_messages_v0(project_id, policy, min_start_time, max_start_time, roles)`
-- (LAM-2703): one row per message the trace's LLM / CACHED calls sent or
-- produced, once each. `message_index` orders a trace's messages in the order
-- the model first saw them (gaps where echoes were dropped), and `message` is
-- the stored message as the instrumentation sent it. `start_time` is the
-- trace's first message, as in `trajectories`.
--
-- `roles` is the set of roles to return, `[]` for all. The query validator
-- derives it from `role = ...` / `role IN (...)` in the caller's WHERE and
-- keeps the WHERE, so it only saves work: content is not looked up for a
-- message whose role is known from its span's hash roles and is outside the
-- set. A message whose role is only known from its content is always looked up.
--
-- `trajectories_v0(project_id, policy, min_start_time, max_start_time)`: one
-- row per trace, `trajectory` a JSON array of every message in order, each
-- `{"span_id", "is_output", "position", "role", "message"}`.
--
-- Order and origin come from the trace's own `spans` hash arrays, not from
-- the origin columns of `trajectory_content`: those record the first span
-- *ingested*, and they miss content a `unique_content`-only writer stored.
-- Inputs count from their span's start, outputs from its end. Content is read
-- once per message through the `spans_v1` dictionary chain, so traces written
-- before `trajectory_content` read the same way. LLM spans without message
-- hashes (legacy, or a non-array payload) contribute their inline payload,
-- split when it is an array.
--
-- An assistant turn resent as history often hashes differently from the
-- output that produced it (OpenAI choices, Gemini candidates). An input-side
-- assistant message is dropped when its agent already produced an output
-- earlier in the trace; an agent is the first input message of its calls,
-- which every call replays. History from earlier traces of a session is kept,
-- since it comes before the agent's first output here.
--
-- `policy` as in `spans_v1`: `maskPii` splices each copy's own masks
-- (`deduped_content` has none, so it is skipped under the mask) and
-- `traceFilters` scope by trace. The content and role expressions sit in their
-- own subquery levels: inlined into every reference, they made planning alone
-- take ~0.5 s.
--
-- Filters on `trace_id` (`=`, `IN (subquery)`) reach the `spans` primary key.
-- Start-time bounds select the traces with an LLM call overlapping the
-- window, then read those traces whole, so a trajectory is never a partial
-- conversation and `start_time` is the trace's first message. Overlapping, not
-- started in: a message's time is its span's start or end, so `start_time` can
-- be a call's end hours after that call started. `spans` is keyed by trace first,
-- so that selection scans the `start_time` of every span in the project.
-- Not joined into `traces_v1`: ClickHouse keeps an unused JOIN in the plan,
-- so every traces query would pay for it.
DROP VIEW IF EXISTS trajectories_v0;
DROP VIEW IF EXISTS trajectory_messages_v0;
CREATE VIEW IF NOT EXISTS trajectory_messages_v0 SQL SECURITY INVOKER AS
SELECT
    trace_id,
    start_time,
    message_index,
    span_id,
    is_output,
    position,
    role,
    content AS message
FROM
(
    SELECT
        trace_id,
        start_time,
        message_index,
        span_id,
        is_output,
        position,
        agent,
        time,
        first_outputs,
        content,
        if(
            known_role NOT IN ('', 'other'),
            known_role,
            transform(
                lower(multiIf(
                    JSONExtractString(content, 'role') != '', JSONExtractString(content, 'role'),
                    JSONExtractString(content, 'message', 'role') != '', JSONExtractString(content, 'message', 'role'),
                    JSONExtractString(content, 'content', 'role')
                )),
                ['user', 'human', 'assistant', 'ai', 'model', 'chatbot', 'agent', 'bot',
                    'system', 'developer', 'tool', 'function', 'ipython', 'toolresult'],
                ['user', 'user', 'assistant', 'assistant', 'assistant', 'assistant', 'assistant',
                    'assistant', 'system', 'system', 'tool', 'tool', 'tool', 'tool'],
                'other'
            )
        ) AS role
    FROM
    (
        SELECT
            trace_id,
            start_time,
            toUInt32(n - 1) AS message_index,
            m.span_id AS span_id,
            m.is_output AS is_output,
            m.position AS position,
            m.role AS known_role,
            m.agent AS agent,
            m.time AS time,
            first_outputs,
            multiIf(
                m.inline != '',
                m.inline,
                -- Outside the requested roles: never returned, so never read.
                NOT (empty({roles:Array(String)}) OR has({roles:Array(String)}, m.role) OR m.role IN ('', 'other')),
                'null',
                JSONExtractBool({policy:String}, 'maskPii'),
                arrayMap(
                    t -> if(tupleElement(t, 3), apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)), '"[PII_MASKED_UNAVAILABLE]"'),
                    [if(
                        dictHas('trajectory_content_dict', tuple(project_id, m.group_id, m.hash)),
                        dictGetOrDefault('trajectory_content_dict', ('content', 'content_masks', 'pii_checked'), tuple(project_id, m.group_id, m.hash), ('', [], false)),
                        dictGetOrDefault('unique_content_dict', ('content', 'content_masks', 'pii_checked'), tuple(project_id, m.group_id, m.hash), ('', [], false))
                    )]
                )[1],
                multiIf(
                    dictHas('trajectory_content_dict', tuple(project_id, m.group_id, m.hash)),
                    dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, m.group_id, m.hash), 'null'),
                    dictHas('unique_content_dict', tuple(project_id, m.group_id, m.hash)),
                    dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, m.group_id, m.hash), 'null'),
                    dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, m.hash), 'null')
                )
            ) AS content
        FROM
        (
            SELECT
                project_id,
                trace_id,
                min(message.time) AS start_time,
                -- At one instant inputs precede outputs and tool definitions
                -- precede messages.
                arraySort(x -> (x.1, x.2, x.3, x.4), groupArray(message)) AS messages,
                minMapIf(map(message.agent, message.time), message.is_output) AS first_outputs
            FROM
            (
                SELECT
                    project_id,
                    trace_id,
                    -- The earliest occurrence.
                    CAST(
                        argMin(item, (item.1, item.2, item.3, item.4)),
                        'Tuple(time DateTime64(9, \'UTC\'), is_output Bool, kind UInt8, position UInt32, role String, hash FixedString(32), group_id String, span_id UUID, agent FixedString(32), inline String)'
                    ) AS message
                FROM
                (
                    SELECT
                        project_id,
                        trace_id,
                        if(raw_input = '', [], if(JSONType(raw_input) = 'Array', JSONExtractArrayRaw(raw_input), [raw_input])) AS inline_input,
                        if(raw_output = '', [], if(JSONType(raw_output) = 'Array', JSONExtractArrayRaw(raw_output), [raw_output])) AS inline_output,
                        if(
                            notEmpty(input_message_hashes),
                            input_message_hashes[1],
                            if(notEmpty(inline_input), SHA256(inline_input[1]), toFixedString('', 32))
                        ) AS agent,
                        -- (time, is_output, kind: 0 tool definitions / 1 message,
                        -- position, role, hash, group, span, agent, inline payload)
                        arrayJoin(arrayConcat(
                            if(
                                tool_definitions_hash != toFixedString('', 32),
                                [(start_time, false, 0, toUInt32(0), 'tool_definitions', tool_definitions_hash, group_id, span_id, agent, '')],
                                []
                            ),
                            arrayMap(
                                (h, n, r) -> (start_time, false, 1, toUInt32(n - 1), r, h, group_id, span_id, agent, ''),
                                input_message_hashes,
                                arrayEnumerate(input_message_hashes),
                                input_roles
                            ),
                            arrayMap(
                                (h, n) -> (out_time, true, 1, toUInt32(n - 1), 'assistant', h, group_id, span_id, agent, ''),
                                output_message_hashes,
                                arrayEnumerate(output_message_hashes)
                            ),
                            arrayMap(
                                (c, n) -> (start_time, false, 1, toUInt32(n - 1), '', SHA256(c), group_id, span_id, agent, c),
                                inline_input,
                                arrayEnumerate(inline_input)
                            ),
                            arrayMap(
                                (c, n) -> (out_time, true, 1, toUInt32(n - 1), 'assistant', SHA256(c), group_id, span_id, agent, c),
                                inline_output,
                                arrayEnumerate(inline_output)
                            )
                        )) AS item
                    FROM
                    (
                        -- Spans hashed on both sides never select `input` / `output`: tool
                        -- spans in the same granules keep their payloads there, and coding
                        -- agents' tool outputs are large. The second branch reads them for
                        -- the other LLM spans; ClickHouse moves its size checks to PREWHERE,
                        -- so granules without such a span skip both columns.
                        WITH
                            dictGetOrDefault(
                                'trace_access_policy_dict',
                                ('user_id', 'metadata'),
                                (project_id, trace_id),
                                ('', '')
                            ) AS trace_scope
                        SELECT
                            project_id,
                            trace_id,
                            span_id,
                            start_time,
                            -- An unset OTLP end is the epoch.
                            greatest(end_time, start_time) AS out_time,
                            if(session_id != '', session_id, toString(trace_id)) AS group_id,
                            input_message_hashes,
                            output_message_hashes,
                            tool_definitions_hash,
                            if(
                                length(input_message_roles) = length(input_message_hashes),
                                arrayMap(x -> toString(x), input_message_roles),
                                arrayResize([''], length(input_message_hashes), '')
                            ) AS input_roles,
                            '' AS raw_input,
                            '' AS raw_output
                        FROM spans
                        WHERE project_id = {project_id:UUID}
                            AND span_type IN (1, 8)
                            -- The bounds pick traces, never spans: a trace with a call
                            -- overlapping the window is read whole. The validator's defaults mean no
                            -- bound, and skip the project-wide trace set.
                            AND (
                                ({min_start_time:DateTime64(9)} <= toDateTime64('1970-01-01 00:00:00', 9)
                                    AND {max_start_time:DateTime64(9)} >= toDateTime64('2099-12-31 00:00:00', 9))
                                OR trace_id IN (
                                    SELECT trace_id
                                    FROM spans
                                    WHERE project_id = {project_id:UUID}
                                        AND span_type IN (1, 8)
                                        AND greatest(end_time, start_time) >= {min_start_time:DateTime64(9)}
                                        AND start_time <= {max_start_time:DateTime64(9)}
                                )
                            )
                            AND input_message_hashes.size0 > 0
                            AND output_message_hashes.size0 > 0
                            AND trace_visible(tupleElement(trace_scope, 1), tupleElement(trace_scope, 2), {policy:String})
                        UNION ALL
                        WITH
                            JSONExtractBool({policy:String}, 'maskPii') AS mask_pii,
                            dictGetOrDefault(
                                'trace_access_policy_dict',
                                ('user_id', 'metadata'),
                                (project_id, trace_id),
                                ('', '')
                            ) AS trace_scope
                        SELECT
                            project_id,
                            trace_id,
                            span_id,
                            start_time,
                            -- An unset OTLP end is the epoch.
                            greatest(end_time, start_time) AS out_time,
                            if(session_id != '', session_id, toString(trace_id)) AS group_id,
                            input_message_hashes,
                            output_message_hashes,
                            tool_definitions_hash,
                            if(
                                length(input_message_roles) = length(input_message_hashes),
                                arrayMap(x -> toString(x), input_message_roles),
                                arrayResize([''], length(input_message_hashes), '')
                            ) AS input_roles,
                            if(
                                empty(input_message_hashes) AND input != '',
                                if(mask_pii, if(pii_checked, apply_pii_masks(input, input_masks), '"[PII_MASKED_UNAVAILABLE]"'), input),
                                ''
                            ) AS raw_input,
                            if(
                                empty(output_message_hashes) AND output != '',
                                if(mask_pii, if(pii_checked, apply_pii_masks(output, output_masks), '"[PII_MASKED_UNAVAILABLE]"'), output),
                                ''
                            ) AS raw_output
                        FROM spans
                        WHERE project_id = {project_id:UUID}
                            AND span_type IN (1, 8)
                            -- Sizes only: the hash arrays themselves are read once, by the branch above.
                            AND (input_message_hashes.size0 = 0 OR output_message_hashes.size0 = 0)
                            -- The bounds pick traces, never spans: a trace with a call
                            -- overlapping the window is read whole. The validator's defaults mean no
                            -- bound, and skip the project-wide trace set.
                            AND (
                                ({min_start_time:DateTime64(9)} <= toDateTime64('1970-01-01 00:00:00', 9)
                                    AND {max_start_time:DateTime64(9)} >= toDateTime64('2099-12-31 00:00:00', 9))
                                OR trace_id IN (
                                    SELECT trace_id
                                    FROM spans
                                    WHERE project_id = {project_id:UUID}
                                        AND span_type IN (1, 8)
                                        AND greatest(end_time, start_time) >= {min_start_time:DateTime64(9)}
                                        AND start_time <= {max_start_time:DateTime64(9)}
                                )
                            )
                            AND trace_visible(tupleElement(trace_scope, 1), tupleElement(trace_scope, 2), {policy:String})
                    )
                )
                GROUP BY project_id, trace_id, item.6
            )
            GROUP BY project_id, trace_id
        )
        ARRAY JOIN messages AS m, arrayEnumerate(messages) AS n
    )
    -- An assistant turn resent after its agent's first output is an echo.
    WHERE NOT (
        role = 'assistant'
        AND NOT is_output
        AND mapContains(first_outputs, agent)
        AND time > first_outputs[agent]
    )
        AND (empty({roles:Array(String)}) OR has({roles:Array(String)}, role))
);

CREATE VIEW IF NOT EXISTS trajectories_v0 SQL SECURITY INVOKER AS
SELECT
    trace_id,
    start_time,
    '[' || arrayStringConcat(arraySort(e -> e.1, groupArray((message_index, element))).2, ',') || ']' AS trajectory
FROM
(
    SELECT
        trace_id,
        start_time,
        message_index,
        '{"span_id":"' || toString(span_id)
            || '","is_output":' || if(is_output, 'true', 'false')
            || ',"position":' || toString(position)
            || ',"role":"' || role
            || '","message":' || message || '}' AS element
    FROM trajectory_messages_v0(
        project_id = {project_id:UUID},
        policy = {policy:String},
        min_start_time = {min_start_time:DateTime64(9)},
        max_start_time = {max_start_time:DateTime64(9)},
        roles = []
    )
)
GROUP BY trace_id, start_time;

-- Unused since it was added in migration 91.
DROP VIEW IF EXISTS signal_trajectory_v0;

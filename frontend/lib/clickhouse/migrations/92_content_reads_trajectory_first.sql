-- Content reads go trajectory_content -> unique_content -> deduped_content
-- (LAM-2679): each lookup falls through only when the table before it has no
-- row for the key, so the order does not depend on when a deployment started
-- writing either table. A hash is a hash of the content, so any table holding
-- it returns the same message (up to key order, and the masks stored with
-- that copy).
--
-- `trajectory_content_dict` (frontend/instrumentation.ts) has the same key as
-- `unique_content_dict`. Every branch is `dictHas` + `dictGetOrDefault` inside
-- `multiIf` / `if`, which short-circuit, so a hash found in trajectory_content
-- never queries the other two dictionaries. `coalesce` / `ifNull` would
-- evaluate every lookup (docs/internal/dedup-search.md).
--
-- The masked branch of `spans_v1` reads the masks stored with whichever copy
-- it returns. `deduped_content` has no masks, so it stays out of that branch.
DROP VIEW IF EXISTS spans_v0;
CREATE VIEW IF NOT EXISTS spans_v0 SQL SECURITY INVOKER AS
    WITH if(session_id != '', session_id, toString(trace_id)) AS dedup_group
    SELECT
        span_id,
        name,
        multiIf(
            span_kind = 0, 'DEFAULT',
            span_kind = 1, 'LLM',
            span_kind = 3, 'EXECUTOR',
            span_kind = 4, 'EVALUATOR',
            span_kind = 5, 'EVALUATION',
            span_kind = 6, 'TOOL',
            span_kind = 7, 'HUMAN_EVALUATOR',
            span_kind = 8, 'CACHED',
            'UNKNOWN'
        ) AS span_type,
        start_time,
        end_time,
        end_time - start_time AS duration,
        input_cost,
        output_cost,
        total_cost,
        input_tokens,
        output_tokens,
        total_tokens,
        cache_read_input_tokens,
        cache_creation_input_tokens,
        reasoning_tokens,
        request_model,
        response_model,
        model,
        trace_id,
        provider,
        path,
        multiIf(
            notEmpty(input_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> multiIf(
                        dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                    ),
                    input_message_hashes
                ),
                ','
            ) || ']',
            input_offloaded,
            dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, false), spans.input),
            spans.input
        ) AS input,
        multiIf(
            notEmpty(output_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> multiIf(
                        dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                    ),
                    output_message_hashes
                ),
                ','
            ) || ']',
            output_offloaded,
            dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, true), spans.output),
            spans.output
        ) AS output,
        if(
            notEmpty(input_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> multiIf(
                        dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                    ),
                    input_message_hashes
                ),
                ','
            ) || ']',
            spans.input
        ) AS input_preview,
        if(
            notEmpty(output_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> multiIf(
                        dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                    ),
                    output_message_hashes
                ),
                ','
            ) || ']',
            spans.output
        ) AS output_preview,
        if(
            tool_definitions_hash != toFixedString('', 32),
            multiIf(
                dictHas('trajectory_content_dict', tuple(project_id, dedup_group, tool_definitions_hash)),
                dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), ''),
                dictHas('unique_content_dict', tuple(project_id, dedup_group, tool_definitions_hash)),
                dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), ''),
                dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, tool_definitions_hash), '')
            ),
            ''
        ) AS tool_definitions,
        multiIf(status = 'error', 'error', status = 'success', 'success', 'success') AS status,
        parent_span_id,
        attributes,
        tags_array AS tags,
        events
    FROM spans
    WHERE project_id = {project_id:UUID};

DROP VIEW IF EXISTS spans_v1;
CREATE VIEW IF NOT EXISTS spans_v1 SQL SECURITY INVOKER AS
    WITH
        if(session_id != '', session_id, toString(trace_id)) AS dedup_group,
        dictGetOrDefault(
            'trace_access_policy_dict',
            ('user_id', 'metadata'),
            (project_id, trace_id),
            ('', '')
        ) AS trace_scope
    SELECT
        span_id,
        name,
        multiIf(
            span_kind = 0, 'DEFAULT',
            span_kind = 1, 'LLM',
            span_kind = 3, 'EXECUTOR',
            span_kind = 4, 'EVALUATOR',
            span_kind = 5, 'EVALUATION',
            span_kind = 6, 'TOOL',
            span_kind = 7, 'HUMAN_EVALUATOR',
            span_kind = 8, 'CACHED',
            'UNKNOWN'
        ) AS span_type,
        start_time,
        end_time,
        end_time - start_time AS duration,
        input_cost,
        output_cost,
        total_cost,
        input_tokens,
        output_tokens,
        total_tokens,
        cache_read_input_tokens,
        cache_creation_input_tokens,
        reasoning_tokens,
        request_model,
        response_model,
        model,
        trace_id,
        provider,
        path,
        if(
            JSONExtractBool({policy:String}, 'maskPii'),
            multiIf(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        t -> if(
                            tupleElement(t, 3),
                            apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                            '"[PII_MASKED_UNAVAILABLE]"'
                        ),
                        arrayMap(
                            h -> if(
                                dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                                dictGetOrDefault(
                                    'trajectory_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                ),
                                dictGetOrDefault(
                                    'unique_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                )
                            ),
                            input_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                input_offloaded,
                arrayMap(
                    t -> if(
                        tupleElement(t, 3),
                        apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                        '"[PII_MASKED_UNAVAILABLE]"'
                    ),
                    [dictGetOrDefault(
                        'spans_large_io_dict',
                        ('content', 'content_masks', 'pii_checked'),
                        tuple(project_id, trace_id, span_id, false),
                        ('', [], false)
                    )]
                )[1],
                if(pii_checked, apply_pii_masks(spans.input, input_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            multiIf(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> multiIf(
                            dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                        ),
                        input_message_hashes
                    ),
                    ','
                ) || ']',
                input_offloaded,
                dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, false), spans.input),
                spans.input
            )
        ) AS input,
        if(
            JSONExtractBool({policy:String}, 'maskPii'),
            multiIf(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        t -> if(
                            tupleElement(t, 3),
                            apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                            '"[PII_MASKED_UNAVAILABLE]"'
                        ),
                        arrayMap(
                            h -> if(
                                dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                                dictGetOrDefault(
                                    'trajectory_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                ),
                                dictGetOrDefault(
                                    'unique_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                )
                            ),
                            output_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                output_offloaded,
                arrayMap(
                    t -> if(
                        tupleElement(t, 3),
                        apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                        '"[PII_MASKED_UNAVAILABLE]"'
                    ),
                    [dictGetOrDefault(
                        'spans_large_io_dict',
                        ('content', 'content_masks', 'pii_checked'),
                        tuple(project_id, trace_id, span_id, true),
                        ('', [], false)
                    )]
                )[1],
                if(pii_checked, apply_pii_masks(spans.output, output_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            multiIf(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> multiIf(
                            dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                        ),
                        output_message_hashes
                    ),
                    ','
                ) || ']',
                output_offloaded,
                dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, true), spans.output),
                spans.output
            )
        ) AS output,
        if(
            JSONExtractBool({policy:String}, 'maskPii'),
            if(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        t -> if(
                            tupleElement(t, 3),
                            apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                            '"[PII_MASKED_UNAVAILABLE]"'
                        ),
                        arrayMap(
                            h -> if(
                                dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                                dictGetOrDefault(
                                    'trajectory_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                ),
                                dictGetOrDefault(
                                    'unique_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                )
                            ),
                            input_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                if(pii_checked, apply_pii_masks(spans.input, input_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            if(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> multiIf(
                            dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                        ),
                        input_message_hashes
                    ),
                    ','
                ) || ']',
                spans.input
            )
        ) AS input_preview,
        if(
            JSONExtractBool({policy:String}, 'maskPii'),
            if(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        t -> if(
                            tupleElement(t, 3),
                            apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                            '"[PII_MASKED_UNAVAILABLE]"'
                        ),
                        arrayMap(
                            h -> if(
                                dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                                dictGetOrDefault(
                                    'trajectory_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                ),
                                dictGetOrDefault(
                                    'unique_content_dict',
                                    ('content', 'content_masks', 'pii_checked'),
                                    tuple(project_id, dedup_group, h),
                                    ('', [], false)
                                )
                            ),
                            output_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                if(pii_checked, apply_pii_masks(spans.output, output_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            if(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> multiIf(
                            dictHas('trajectory_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictHas('unique_content_dict', tuple(project_id, dedup_group, h)),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null'),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null')
                        ),
                        output_message_hashes
                    ),
                    ','
                ) || ']',
                spans.output
            )
        ) AS output_preview,
        if(
            tool_definitions_hash != toFixedString('', 32),
            if(
                JSONExtractBool({policy:String}, 'maskPii'),
                -- Single-element arrayMap so the dict tuple is fetched once.
                arrayMap(
                    t -> if(
                        tupleElement(t, 3),
                        apply_pii_masks(tupleElement(t, 1), tupleElement(t, 2)),
                        '"[PII_MASKED_UNAVAILABLE]"'
                    ),
                    [if(
                        dictHas('trajectory_content_dict', tuple(project_id, dedup_group, tool_definitions_hash)),
                        dictGetOrDefault(
                            'trajectory_content_dict',
                            ('content', 'content_masks', 'pii_checked'),
                            tuple(project_id, dedup_group, tool_definitions_hash),
                            ('', [], false)
                        ),
                        dictGetOrDefault(
                            'unique_content_dict',
                            ('content', 'content_masks', 'pii_checked'),
                            tuple(project_id, dedup_group, tool_definitions_hash),
                            ('', [], false)
                        )
                    )]
                )[1],
                multiIf(
                    dictHas('trajectory_content_dict', tuple(project_id, dedup_group, tool_definitions_hash)),
                    dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), ''),
                    dictHas('unique_content_dict', tuple(project_id, dedup_group, tool_definitions_hash)),
                    dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), ''),
                    dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, tool_definitions_hash), '')
                )
            ),
            ''
        ) AS tool_definitions,
        multiIf(status = 'error', 'error', status = 'success', 'success', 'success') AS status,
        parent_span_id,
        attributes,
        tags_array AS tags,
        events
    FROM spans
    WHERE project_id = {project_id:UUID}
        AND trace_visible(tupleElement(trace_scope, 1), tupleElement(trace_scope, 2), {policy:String});

-- `trace_outputs_v0`: the output hashes were stored under the session group if
-- the session was known at ingest, else the trace group. Each group is tried in
-- trajectory_content first, then unique_content, then deduped_content.
DROP VIEW IF EXISTS default.trace_outputs_v0;
CREATE VIEW IF NOT EXISTS default.trace_outputs_v0 SQL SECURITY INVOKER AS
WITH
    ifNull(session_id, '') AS session_group,
    toString(trace_id) AS trace_group
SELECT
    trace_id,
    arrayMap(
        h -> multiIf(
            session_group != '' AND dictHas('trajectory_content_dict', tuple(project_id, session_group, h)),
            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, session_group, h), ''),
            dictHas('trajectory_content_dict', tuple(project_id, trace_group, h)),
            dictGetOrDefault('trajectory_content_dict', 'content', tuple(project_id, trace_group, h), ''),
            session_group != '' AND dictHas('unique_content_dict', tuple(project_id, session_group, h)),
            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, session_group, h), ''),
            dictHas('unique_content_dict', tuple(project_id, trace_group, h)),
            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, trace_group, h), ''),
            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), '')
        ),
        arrayMap(
            i -> unhex(substring(ifNull(output_hashes, ''), i * 64 + 1, 64)),
            range(intDiv(length(ifNull(output_hashes, '')), 64))
        )
    ) AS agent_output
FROM default.traces_static FINAL
PREWHERE project_id = {project_id:UUID}
WHERE notEmpty(ifNull(output_hashes, ''));

-- `signal_trajectory_v0`: migration 91's body. Its fallback for hashes with no
-- stored row in the trace's window reads the same chain. A row can be in
-- trajectory_content but outside that window, when a later trace of the
-- session was ingested first.
DROP VIEW IF EXISTS signal_trajectory_v0;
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
                greatest(e.end_time, t.start_time),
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
            -- Clamped: an unset OTLP end is the epoch, as on the write side.
            if(item.3, greatest(end_time, start_time), start_time) AS start_time,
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
                -- Zip the arrays: `arr[i]` inside a lambda over
                -- `arrayEnumerate(arr)` copies the whole array per element,
                -- O(n^2) memory (1.78 GB for one 40-call prod trace).
                arrayJoin(arrayConcat(
                    arrayMap(
                        (h, i, r) -> (h, toUInt32(i - 1), false, r),
                        input_message_hashes,
                        arrayEnumerate(input_message_hashes),
                        if(
                            length(input_message_roles) = length(input_message_hashes),
                            arrayMap(x -> toString(x), input_message_roles),
                            arrayResize([''], length(input_message_hashes), '')
                        )
                    ),
                    arrayMap(
                        (h, i) -> (h, toUInt32(i - 1), true, ''),
                        output_message_hashes,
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
                (kept.2, kept.3, kept.4),
                CAST(
                    multiIf(
                        dictHas('trajectory_content_dict', tuple({project_id:UUID}, origin.1, content_hash)),
                        dictGetOrDefault(
                            'trajectory_content_dict', ('content', 'content_masks', 'pii_checked'),
                            tuple({project_id:UUID}, origin.1, content_hash), ('null', [], false)
                        ),
                        dictHas('unique_content_dict', tuple({project_id:UUID}, origin.1, content_hash)),
                        dictGetOrDefault(
                            'unique_content_dict', ('content', 'content_masks', 'pii_checked'),
                            tuple({project_id:UUID}, origin.1, content_hash), ('null', [], false)
                        ),
                        (dictGetOrDefault('deduped_content_dict', 'content', tuple({project_id:UUID}, content_hash), 'null'), [], false)
                    ),
                    'Tuple(String, Array(Tuple(start UInt32, end UInt32, label String)), Bool)'
                )
            ) AS fetched,
            fetched.1 AS content,
            fetched.2 AS content_masks,
            fetched.3 AS pii_checked,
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

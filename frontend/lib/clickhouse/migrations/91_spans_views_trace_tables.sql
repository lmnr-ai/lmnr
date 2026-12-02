-- `spans_v0` / `spans_v1` on the per-trace tables (LAM-2620, phase 3).
--
-- Each view is a UNION ALL of two branches split by span `start_time` at
-- `trace_tables_cutover()`: before it, migration 88's body over `spans`
-- unchanged; from it on, the same columns over `trace_spans`. A span lives in
-- exactly one branch, so a trace that straddles the cutover still reads whole.
-- The cutover's scalar subquery is evaluated once per query, so partition
-- pruning on `start_time` drops the branch a time-bounded query cannot reach.
--
-- The cutover must not precede the moment every writer had
-- `TRACE_TABLES_WRITE_ENABLED` on (plus queue lag): `trace_spans` has no rows
-- from before it. Latest `set_at` wins, so a rollback is one more row with the
-- far-future value. An empty table reads as far future: every span from
-- `spans`, exactly today's views.
--
-- What the `trace_spans` branch drops compared with the legacy one:
-- - the group key: content is keyed by `(project, owner trace, hash)`, with
--   the owner read off the span's own `foreign_refs` (this trace when absent);
-- - the second dictionary: `deduped_content` predates `trace_spans`, so each
--   hash is one lookup instead of up to three;
-- - `span_kind` decoding: `span_type` / `status` are enums (`toString`), and
--   `path` is an array joined back to the dotted string.
-- Column types are kept: token counts are cast back to `Int64`, PIPELINE spans
-- still read as `UNKNOWN`.
--
-- `trace_content_dict` (COMPLEX_KEY_DIRECT over `trace_content`, created by
-- `ensureContentDicts` in frontend/instrumentation.ts): its key is the table's
-- primary key, so a lookup reads the granules that hold the trace instead of
-- one per part, and there is no cache to hold message bodies between queries.
--
-- No FINAL on `trace_spans`: a redelivered batch shows a duplicate row until
-- the merge, as `spans` (plain MergeTree) does today.
CREATE TABLE IF NOT EXISTS trace_tables_cutover
(
    cutover DateTime64(9, 'UTC'),
    set_at DateTime64(9, 'UTC') DEFAULT now64(9)
)
ENGINE = MergeTree
ORDER BY set_at;

CREATE FUNCTION IF NOT EXISTS trace_tables_cutover AS () -> (
    SELECT if(count() = 0, toDateTime64('2262-01-01 00:00:00', 9, 'UTC'), argMax(cutover, set_at))
    FROM trace_tables_cutover
);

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
                    h -> if(
                        isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                    h -> if(
                        isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                    h -> if(
                        isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                    h -> if(
                        isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                        dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                        dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
                    ),
                    output_message_hashes
                ),
                ','
            ) || ']',
            spans.output
        ) AS output_preview,
        if(
            tool_definitions_hash != toFixedString('', 32),
            if(
                isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash))),
                dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, tool_definitions_hash), ''),
                dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), '')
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
        AND spans.start_time < trace_tables_cutover()
UNION ALL
    SELECT
        span_id,
        name,
        if(span_type = 'PIPELINE', 'UNKNOWN', toString(span_type)) AS span_type,
        start_time,
        end_time,
        end_time - start_time AS duration,
        input_cost,
        output_cost,
        total_cost,
        toInt64(input_tokens) AS input_tokens,
        toInt64(output_tokens) AS output_tokens,
        toInt64(total_tokens) AS total_tokens,
        cache_read_input_tokens,
        cache_creation_input_tokens,
        reasoning_tokens,
        request_model,
        response_model,
        model,
        trace_id,
        provider,
        arrayStringConcat(path, '.') AS path,
        multiIf(
            notEmpty(input_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                    input_message_hashes
                ),
                ','
            ) || ']',
            input_offloaded,
            dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, false), trace_spans.input),
            trace_spans.input
        ) AS input,
        multiIf(
            notEmpty(output_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                    output_message_hashes
                ),
                ','
            ) || ']',
            output_offloaded,
            dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, true), trace_spans.output),
            trace_spans.output
        ) AS output,
        if(
            notEmpty(input_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                    input_message_hashes
                ),
                ','
            ) || ']',
            trace_spans.input
        ) AS input_preview,
        if(
            notEmpty(output_message_hashes),
            '[' || arrayStringConcat(
                arrayMap(
                    h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                    output_message_hashes
                ),
                ','
            ) || ']',
            trace_spans.output
        ) AS output_preview,
        if(
            tool_definitions_hash != toFixedString('', 32),
            dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, tool_definitions_hash), foreign_refs[tool_definitions_hash], trace_id), tool_definitions_hash), ''),
            ''
        ) AS tool_definitions,
        toString(status) AS status,
        parent_span_id,
        attributes,
        tags,
        events
    FROM trace_spans
    WHERE project_id = {project_id:UUID}
        AND trace_spans.start_time >= trace_tables_cutover();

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
                            h -> dictGetOrDefault(
                                'unique_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, dedup_group, h),
                                ('', [], false)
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
                        h -> if(
                            isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                            h -> dictGetOrDefault(
                                'unique_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, dedup_group, h),
                                ('', [], false)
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
                        h -> if(
                            isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                            h -> dictGetOrDefault(
                                'unique_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, dedup_group, h),
                                ('', [], false)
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
                        h -> if(
                            isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                            h -> dictGetOrDefault(
                                'unique_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, dedup_group, h),
                                ('', [], false)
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
                        h -> if(
                            isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, h))),
                            dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, h), 'null'),
                            dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, h), 'null')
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
                    [dictGetOrDefault(
                        'unique_content_dict',
                        ('content', 'content_masks', 'pii_checked'),
                        tuple(project_id, dedup_group, tool_definitions_hash),
                        ('', [], false)
                    )]
                )[1],
                if(
                    isNull(dictGetOrNull('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash))),
                    dictGetOrDefault('deduped_content_dict', 'content', tuple(project_id, tool_definitions_hash), ''),
                    dictGetOrDefault('unique_content_dict', 'content', tuple(project_id, dedup_group, tool_definitions_hash), '')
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
        AND spans.start_time < trace_tables_cutover()
        AND trace_visible(tupleElement(trace_scope, 1), tupleElement(trace_scope, 2), {policy:String})
UNION ALL
    WITH
        dictGetOrDefault(
            'trace_access_policy_dict',
            ('user_id', 'metadata'),
            (project_id, trace_id),
            ('', '')
        ) AS trace_scope
    SELECT
        span_id,
        name,
        if(span_type = 'PIPELINE', 'UNKNOWN', toString(span_type)) AS span_type,
        start_time,
        end_time,
        end_time - start_time AS duration,
        input_cost,
        output_cost,
        total_cost,
        toInt64(input_tokens) AS input_tokens,
        toInt64(output_tokens) AS output_tokens,
        toInt64(total_tokens) AS total_tokens,
        cache_read_input_tokens,
        cache_creation_input_tokens,
        reasoning_tokens,
        request_model,
        response_model,
        model,
        trace_id,
        provider,
        arrayStringConcat(path, '.') AS path,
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
                            h -> dictGetOrDefault(
                                'trace_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h),
                                ('', [], false)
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
                if(pii_checked, apply_pii_masks(trace_spans.input, input_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            multiIf(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                        input_message_hashes
                    ),
                    ','
                ) || ']',
                input_offloaded,
                dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, false), trace_spans.input),
                trace_spans.input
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
                            h -> dictGetOrDefault(
                                'trace_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h),
                                ('', [], false)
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
                if(pii_checked, apply_pii_masks(trace_spans.output, output_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            multiIf(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                        output_message_hashes
                    ),
                    ','
                ) || ']',
                output_offloaded,
                dictGetOrDefault('spans_large_io_dict', 'content', tuple(project_id, trace_id, span_id, true), trace_spans.output),
                trace_spans.output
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
                            h -> dictGetOrDefault(
                                'trace_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h),
                                ('', [], false)
                            ),
                            input_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                if(pii_checked, apply_pii_masks(trace_spans.input, input_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            if(
                notEmpty(input_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                        input_message_hashes
                    ),
                    ','
                ) || ']',
                trace_spans.input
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
                            h -> dictGetOrDefault(
                                'trace_content_dict',
                                ('content', 'content_masks', 'pii_checked'),
                                tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h),
                                ('', [], false)
                            ),
                            output_message_hashes
                        )
                    ),
                    ','
                ) || ']',
                if(pii_checked, apply_pii_masks(trace_spans.output, output_masks), '"[PII_MASKED_UNAVAILABLE]"')
            ),
            if(
                notEmpty(output_message_hashes),
                '[' || arrayStringConcat(
                    arrayMap(
                        h -> dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, h), foreign_refs[h], trace_id), h), 'null'),
                        output_message_hashes
                    ),
                    ','
                ) || ']',
                trace_spans.output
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
                    [dictGetOrDefault(
                        'trace_content_dict',
                        ('content', 'content_masks', 'pii_checked'),
                        tuple(project_id, if(mapContains(foreign_refs, tool_definitions_hash), foreign_refs[tool_definitions_hash], trace_id), tool_definitions_hash),
                        ('', [], false)
                    )]
                )[1],
                dictGetOrDefault('trace_content_dict', 'content', tuple(project_id, if(mapContains(foreign_refs, tool_definitions_hash), foreign_refs[tool_definitions_hash], trace_id), tool_definitions_hash), '')
            ),
            ''
        ) AS tool_definitions,
        toString(status) AS status,
        parent_span_id,
        attributes,
        tags,
        events
    FROM trace_spans
    WHERE project_id = {project_id:UUID}
        AND trace_spans.start_time >= trace_tables_cutover()
        AND trace_visible(tupleElement(trace_scope, 1), tupleElement(trace_scope, 2), {policy:String});

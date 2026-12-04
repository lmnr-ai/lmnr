-- Trajectory read (LAM-2651): the conversation a trace belongs to, in one query.
--
-- The trace's conversation is its session (`traces_static.session_id`) plus
-- its own trace-id group, which holds what it wrote before the session was
-- known. Content is read up to 5 minutes past the trace's end, so a trace in
-- the middle of a session does not see later turns. Each content row is joined
-- to the span it first appeared in when that span belongs to this trace.
-- Content first seen in another trace of the session has empty span columns
-- (`span_type` 0, `span_name` ''), not NULL. The `spans` subquery needs its own `trace_id` filter because
-- ClickHouse does not push join keys into the right-hand side.
--
-- Returns raw content and its PII masks with no policy applied, so it is for
-- system reads only and stays out of the SQL editor. Callers should set
-- `use_skip_indexes_if_final = 1` for the `session_id` bloom filter.
-- Rows exist only for content written with TRAJECTORY_CONTENT_WRITE_ENABLED.
CREATE VIEW IF NOT EXISTS trajectory_v0 AS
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
    SELECT *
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
        AND start_time <= (
            SELECT max(end_time) + INTERVAL 5 MINUTE
            FROM traces_agg
            WHERE project_id = {project_id:UUID} AND id = {trace_id:UUID}
        )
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

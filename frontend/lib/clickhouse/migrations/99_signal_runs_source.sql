-- Where a run comes from: 'REALTIME', 'BACKFILL', 'API' or 'LEGACY_GATEWAY'. Rows written before
-- this column read the default: a nil signal_id was a gateway call, a non-nil job_id a backfill.
ALTER TABLE signal_runs ADD COLUMN IF NOT EXISTS source LowCardinality(String) DEFAULT multiIf(
    signal_id = toUUID('00000000-0000-0000-0000-000000000000'), 'LEGACY_GATEWAY',
    job_id != toUUID('00000000-0000-0000-0000-000000000000'), 'BACKFILL',
    'REALTIME'
);

DROP VIEW IF EXISTS signal_runs_v0;
CREATE VIEW signal_runs_v0 SQL SECURITY INVOKER AS
    SELECT
        project_id,
        signal_id,
        job_id,
        trigger_id,
        run_id,
        trace_id,
        error_message,
        multiIf(
            status = 0, 'PROCESSING',
            status = 1, 'COMPLETED',
            status = 2, 'FAILED',
            status = 3, 'PENDING',
            'UNKNOWN'
        ) AS status,
        multiIf(mode = 0, 'BATCH', mode = 1, 'REALTIME', 'UNKNOWN') AS mode,
        event_id,
        updated_at,
        input_tokens,
        cache_read_tokens,
        output_tokens,
        signal_version,
        credit_applied,
        source
    FROM signal_runs FINAL
    WHERE project_id={project_id:UUID};

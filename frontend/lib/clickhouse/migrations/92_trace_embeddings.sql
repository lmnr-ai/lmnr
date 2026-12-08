-- AI search (LAM-2669): one embedding per trace, replacing the per-step
-- vectors of migration 91. The app-server embeds a trace when the project's
-- trace-end trigger fires (`projects.settings.traceEndTrigger`), from its
-- `trajectory_content` messages compressed to a fixed token budget; `text` is
-- that compressed input. A trace re-embedded later (another trigger) replaces
-- its row: ReplacingMergeTree on `embedded_at`.
--
-- Not a column of `traces_static`: that table is a CoalescingMergeTree, which
-- keeps the last non-NULL value per column, and an `Array` cannot be NULL, so
-- every ingest insert would clobber the vector with `[]`.
CREATE TABLE IF NOT EXISTS trace_embeddings
(
    `project_id` UUID,
    `trace_id` UUID,
    -- The `trajectory_content` group: session id, or the trace id without one.
    `session_id` String,
    `start_time` DateTime64(9, 'UTC'),
    `embedded_at` DateTime64(9, 'UTC') DEFAULT now64(9),
    `model` LowCardinality(String),
    `text` String CODEC(ZSTD(3)),
    `estimated_tokens` UInt32,
    `embedding` Array(Float32) CODEC(ZSTD(1))
)
ENGINE = ReplacingMergeTree(embedded_at)
ORDER BY (project_id, trace_id)
SETTINGS index_granularity = 1024;

ALTER TABLE trajectory_content DROP COLUMN IF EXISTS embedding;

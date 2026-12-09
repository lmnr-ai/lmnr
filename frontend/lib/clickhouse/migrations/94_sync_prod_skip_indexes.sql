-- Skip indexes that Laminar Cloud already has (added by hand) and self-hosted
-- installs did not (LAM-2684). Names and definitions match Cloud exactly.
-- Don't run this file on Cloud: the ADDs are no-ops there, but each
-- MATERIALIZE INDEX would rebuild an index that is already built.
--
-- Most of these sit on a sort-key column that is not the leading one. The
-- primary key still pins the key range in every part whose min/max spans the
-- value -- about one granule per part, whether or not the part holds the
-- value -- so a bloom filter on that column is what skips the other parts.
-- Measured on 26.5, one trace in a 30-part `spans`: 30 granules from the
-- primary key alone, 3 with `idx_trace_id`.

-- Trace lookups, the hottest `spans` read.
ALTER TABLE spans ADD INDEX IF NOT EXISTS idx_trace_id trace_id TYPE bloom_filter GRANULARITY 1;
ALTER TABLE spans MATERIALIZE INDEX idx_trace_id;
-- Lookups that carry a span id but no trace id (`/v1/tag`, a span opened
-- without its trace) would otherwise scan the whole project.
ALTER TABLE spans ADD INDEX IF NOT EXISTS spans_project_id_span_id_bf_idx (project_id, span_id) TYPE bloom_filter GRANULARITY 1;
ALTER TABLE spans MATERIALIZE INDEX spans_project_id_span_id_bf_idx;

ALTER TABLE spans_large_io ADD INDEX IF NOT EXISTS idx_trace trace_id TYPE bloom_filter GRANULARITY 1;
ALTER TABLE spans_large_io MATERIALIZE INDEX idx_trace;

-- `unique_content_dict` lookups: `group_id` skips parts without the
-- conversation, `content_hash` the parts that hold it but not the message.
ALTER TABLE unique_content ADD INDEX IF NOT EXISTS unique_content_idx_group_id group_id TYPE bloom_filter GRANULARITY 1;
ALTER TABLE unique_content MATERIALIZE INDEX unique_content_idx_group_id;
ALTER TABLE unique_content ADD INDEX IF NOT EXISTS idx_content_hash content_hash TYPE bloom_filter GRANULARITY 1;
ALTER TABLE unique_content MATERIALIZE INDEX idx_content_hash;

-- Created by migration 19, lost when migration 32 rebuilt the table.
ALTER TABLE evaluation_datapoints ADD INDEX IF NOT EXISTS idx_project_eval_id_datapoint_id (project_id, evaluation_id, id) TYPE bloom_filter GRANULARITY 1;
ALTER TABLE evaluation_datapoints MATERIALIZE INDEX idx_project_eval_id_datapoint_id;

-- Usage and limit queries filter on project and time with no trace id.
ALTER TABLE browser_session_events ADD INDEX IF NOT EXISTS idx_timestamp timestamp TYPE minmax GRANULARITY 1;
ALTER TABLE browser_session_events MATERIALIZE INDEX idx_timestamp;

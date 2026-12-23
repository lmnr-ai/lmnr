-- The LLM clusterer (LAM-2609) replaces the organic clusterer.
--
-- A defined cluster's one-sentence membership check. The LLM clusterer writes it
-- once, when an undefined L0 cluster reaches critical mass and becomes a visible
-- L1, and shows it to every later join call; it is never rewritten. Empty for
-- L0s, L2 parents, and the organic clusterer's clusters until defined. Appended
-- last: the app-server's `CHCluster` row maps columns by position, and ADD COLUMN
-- appends.
ALTER TABLE signal_event_clusters ADD COLUMN IF NOT EXISTS definition String DEFAULT '';

-- The organic clusterer's visible clusters (L1) stay, and each gets its definition
-- the next time a finding joins it. Its hidden clusters (L0) and parents (L2+) are
-- deleted, not re-clustered: their findings stay unclustered, and new findings form
-- new clusters. Only in signals with no defined cluster, so a manual re-run (Cloud
-- applies migrations by hand) leaves the LLM clusterer's own clusters alone.
--
-- Deletes by key, every version: a tombstone needs `is_deleted`, which the table
-- lacks until rebuild-signal-clusters swaps it in, after migrations run.
-- The DELETE must be done before the migration returns: rebuild-signal-clusters
-- starts right after and copies whatever rows are still there. That is ClickHouse's
-- default; pinned here in case a server profile changes it.
SET lightweight_deletes_sync = 2;

DELETE FROM signal_event_clusters
WHERE (project_id, signal_id, id) IN (
    SELECT project_id, signal_id, id
    FROM signal_event_clusters FINAL
    WHERE level != 1
      AND signal_id NOT IN (SELECT signal_id FROM signal_event_clusters FINAL WHERE definition != '')
);

-- The L1s lost their parents and their children (the L0s under them) above. Their
-- findings are their own rows, so `num_signal_events` stays.
INSERT INTO signal_event_clusters
SELECT * REPLACE (
    toUUID('00000000-0000-0000-0000-000000000000') AS parent_id,
    toUInt16(0) AS num_children_clusters,
    greatest(src.updated_at + toIntervalNanosecond(1), now64(9, 'UTC')) AS updated_at
)
FROM signal_event_clusters AS src FINAL
WHERE src.level = 1
  AND (src.parent_id != toUUID('00000000-0000-0000-0000-000000000000') OR src.num_children_clusters > 0)
  AND src.signal_id NOT IN (SELECT signal_id FROM signal_event_clusters FINAL WHERE definition != '');

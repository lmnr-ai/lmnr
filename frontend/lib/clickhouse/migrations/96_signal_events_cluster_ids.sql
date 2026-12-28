-- The event's own `timestamp` on its membership rows, so a cluster's events can
-- be listed and counted by time from `signal_event_summaries` alone (its sort
-- key starts with `cluster_id`) instead of a FINAL read of the whole signal.
-- Epoch means "not stamped": rows written before the clusterer filled it, until
-- `scripts/backfill-summary-event-timestamps.ts` (self-hosted) or a hand-run
-- backfill (Cloud) stamps them. Nothing reads it yet.
ALTER TABLE signal_event_summaries
    ADD COLUMN IF NOT EXISTS event_timestamp DateTime64(9, 'UTC') DEFAULT toDateTime64(0, 9, 'UTC')
    AFTER trace_start_time;

-- `signal_events_v0` (body from migration 83) gains a `cluster_ids` param.
-- Non-empty, it keeps only the events whose membership is in one of those
-- clusters or below them, which is
-- what `has(clusters, x)` / `has(leaf_clusters, x)` / `hasAny(...)` select:
-- `clusters` and `leaf_clusters` are each membership plus its ancestors. The
-- set is resolved from `signal_event_summaries` by its `(project_id,
-- signal_id, cluster_id)` key, and it bounds both the `FINAL` read of
-- `signal_events` (on the `id` key column, so every version of an event is
-- kept or dropped together) and the per-event membership GROUP BY. The empty
-- array is the "no filter" sentinel, as for `signal_ids`. The query engine
-- derives it from the WHERE and widens to `[]` whenever narrowing is unproven,
-- so the caller's predicate still decides the rows; this is pruning only.
--
-- The cluster set errs to a superset (deleted clusters, a stale dict),
-- never a subset: `clusters_dict` is the same source the output columns use.
-- Parameterized views have no defaults, so an app-server that does not pass
-- `cluster_ids` fails every `signal_events` read until it is redeployed.
DROP VIEW IF EXISTS default.signal_events_v0;
CREATE VIEW signal_events_v0
SQL SECURITY INVOKER
AS
SELECT
    e.id AS id,
    e.project_id AS project_id,
    e.signal_id AS signal_id,
    dictGetOrDefault('signals_dict', 'name', (e.project_id, e.signal_id), '') AS signal_name,
    e.trace_id AS trace_id,
    e.run_id AS run_id,
    signal_name AS name,
    e.payload AS payload,
    e.timestamp AS timestamp,
    e.severity AS severity,
    e.signal_version AS signal_version,
    arrayFilter(
        c -> dictGetOrDefault('clusters_dict', 'level', (e.project_id, c), toUInt8(0)) >= 1,
        ifNull(ca.all_cluster_ids, [])
    ) AS clusters,
    arrayFilter(
        c -> dictGetOrDefault('clusters_dict', 'level', (e.project_id, c), toUInt8(0)) = 1,
        ifNull(ca.all_cluster_ids, [])
    ) AS leaf_clusters,
    CAST(arrayMap(
        c -> tuple(
            c,
            dictGetOrDefault('clusters_dict', 'name', (e.project_id, c), ''),
            dictGetOrDefault('clusters_dict', 'level', (e.project_id, c), toUInt8(0))
        ),
        arrayFilter(
            c -> dictGetOrDefault('clusters_dict', 'level', (e.project_id, c), toUInt8(0)) >= 1,
            ifNull(ca.all_cluster_ids, [])
        )
    ), 'Array(Tuple(id UUID, name String, level UInt8))') AS cluster_details
FROM default.signal_events AS e FINAL
LEFT JOIN
(
    SELECT
        project_id,
        signal_id,
        event_id,
        arrayFilter(
            c -> dictHas('clusters_dict', (project_id, c)),
            arrayDistinct(arrayFlatten(arrayMap(
                c -> arrayPushFront(
                    dictGetOrDefault('clusters_dict', 'path', (project_id, c), []),
                    c
                ),
                groupUniqArray(cluster_id)
            )))
        ) AS all_cluster_ids
    FROM default.signal_event_summaries
    PREWHERE project_id = {project_id:UUID}
        AND (empty({signal_ids:Array(UUID)}) OR signal_id IN {signal_ids:Array(UUID)})
    -- By event, not by cluster: a kept event still lists all its clusters.
    WHERE empty({cluster_ids:Array(UUID)}) OR event_id IN (
        SELECT event_id
        FROM default.signal_event_summaries
        PREWHERE project_id = {project_id:UUID}
            AND (empty({signal_ids:Array(UUID)}) OR signal_id IN {signal_ids:Array(UUID)})
            AND cluster_id IN (
                SELECT id
                FROM default.signal_event_clusters
                PREWHERE project_id = {project_id:UUID}
                    AND (empty({signal_ids:Array(UUID)}) OR signal_id IN {signal_ids:Array(UUID)})
                WHERE hasAny(
                    arrayPushFront(dictGetOrDefault('clusters_dict', 'path', (project_id, id), []), id),
                    {cluster_ids:Array(UUID)}
                )
            )
    )
    GROUP BY project_id, signal_id, event_id
) AS ca ON (e.project_id = ca.project_id) AND (e.signal_id = ca.signal_id) AND (e.id = ca.event_id)
WHERE e.project_id = {project_id:UUID}
    AND (empty({cluster_ids:Array(UUID)}) OR e.id IN (
        SELECT event_id
        FROM default.signal_event_summaries
        PREWHERE project_id = {project_id:UUID}
            AND (empty({signal_ids:Array(UUID)}) OR signal_id IN {signal_ids:Array(UUID)})
            AND cluster_id IN (
                SELECT id
                FROM default.signal_event_clusters
                PREWHERE project_id = {project_id:UUID}
                    AND (empty({signal_ids:Array(UUID)}) OR signal_id IN {signal_ids:Array(UUID)})
                WHERE hasAny(
                    arrayPushFront(dictGetOrDefault('clusters_dict', 'path', (project_id, id), []), id),
                    {cluster_ids:Array(UUID)}
                )
            )
    ));

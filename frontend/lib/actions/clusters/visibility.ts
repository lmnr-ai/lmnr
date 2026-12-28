// Which clusters users see: L1s with at least `MIN_SHOWN_EVENTS` findings (`num_signal_events`);
// parents (L2+) are never shown. The app-server reports and alerts on a cluster when it reaches
// the same number (`MIN_SHOWN_EVENTS` in `clustering/private/clusterer/tuning.rs`); change both
// together.

export const MIN_SHOWN_EVENTS = 5;

/** Over the `clusters` view: the cluster is shown. */
export const SHOWN_CLUSTER_CONDITION = `level = 1 AND num_signal_events >= ${MIN_SHOWN_EVENTS}`;

/** SQL selecting the shown cluster ids of the signals matched by `signalCondition` (on `signal_id`). */
export const shownClusterIdsQuery = (signalCondition: string): string =>
  `SELECT id FROM clusters WHERE ${signalCondition} AND ${SHOWN_CLUSTER_CONDITION}`;

/**
 * Over `signal_events`: the event is in no shown cluster, so the UI counts it as unclustered. Events of
 * hidden clusters land here too, which keeps the clusters plus unclustered covering every event.
 */
export const outsideShownClustersCondition = (signalCondition: string): string =>
  `NOT hasAny(leaf_clusters, (SELECT groupArray(id) FROM (${shownClusterIdsQuery(signalCondition)})))`;

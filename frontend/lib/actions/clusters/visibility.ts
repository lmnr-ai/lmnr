// Which clusters users see. Only L1s are ever shown; parents (L2+) are not. Same rule as the
// app-server's `clustering/private/visibility.rs`, which alerts on a cluster when it is first
// shown; change both together.

/** Distinct events from which an L1 cluster is shown whatever their severity. */
export const MIN_SHOWN_EVENTS = 5;
/** Below that, the events' mean severity (0 info, 1 warning, 2 critical) must round to critical. */
export const CRITICAL_MEAN_SEVERITY = 1.5;

export const isShownCluster = (events: number, meanSeverity: number): boolean =>
  events >= MIN_SHOWN_EVENTS || meanSeverity >= CRITICAL_MEAN_SEVERITY;

/** `isShownCluster` as a HAVING condition over `signal_events` rows grouped by L1 cluster. */
export const shownClusterHaving = (severity = "severity"): string =>
  `(count() >= ${MIN_SHOWN_EVENTS} OR avg(${severity}) >= ${CRITICAL_MEAN_SEVERITY})`;

/** SQL selecting the shown L1 ids of the signals matched by `signalCondition` (on `signal_id`). */
export const shownClusterIdsQuery = (signalCondition: string): string => `
  SELECT cluster_id
  FROM signal_events
  ARRAY JOIN leaf_clusters AS cluster_id
  WHERE ${signalCondition}
  GROUP BY cluster_id
  HAVING ${shownClusterHaving()}`;

/**
 * Over `signal_events`: the event is in no shown L1, so the UI counts it as unclustered. Events of
 * hidden clusters land here too, which keeps the clusters plus unclustered covering every event.
 */
export const outsideShownClustersCondition = (signalCondition: string): string =>
  `NOT hasAny(leaf_clusters, (SELECT groupArray(cluster_id) FROM (${shownClusterIdsQuery(signalCondition)})))`;

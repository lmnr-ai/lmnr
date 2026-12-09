// Which clusters users see. Same rule as the app-server's `clustering/private/visibility.rs`,
// which alerts on a cluster when it is first shown; change both together.
import { type EventCluster } from "./types";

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

/** Keeps the shown L1s and the clusters above them; a parent with no shown L1 below goes too. */
export const hideUnshownClusters = (clusters: EventCluster[], shownL1: Set<string>): EventCluster[] => {
  const byId = new Map(clusters.map((c) => [c.id, c]));
  const kept = new Set<string>();
  for (const leaf of clusters) {
    if (leaf.level !== 1 || !shownL1.has(leaf.id)) continue;
    // `kept` doubles as the guard against a cyclic parent chain.
    let current: EventCluster | undefined = leaf;
    while (current && !kept.has(current.id)) {
      kept.add(current.id);
      current = current.parentId ? byId.get(current.parentId) : undefined;
    }
  }
  return clusters.filter((c) => kept.has(c.id));
};

import { z } from "zod/v4";

import { executeQuery } from "@/lib/actions/sql";
import { chDateTime, type TraceCluster } from "@/lib/actions/traces/clusters";

export const GetSessionsClustersSchema = z.object({
  projectId: z.guid(),
  sessionIds: z.array(z.string().min(1)).min(1).max(100),
  // Earliest session start on the page.
  startTime: chDateTime.optional(),
  // The table's own range end, not the sessions' last end: in-flight traces store an epoch-0 end,
  // so a session's last end can precede its newest trace.
  endTime: chDateTime.optional(),
});

// L1 only, matching the traces table: ancestors are coarser groupings of the same events.
const buildQuery = (hasStart: boolean, hasEnd: boolean) => `
  SELECT session_id AS sessionId, c.id AS clusterId, c.name AS clusterName, c.signal_id AS signalId
  FROM traces
  ARRAY JOIN clusters AS c
  WHERE session_id IN ({sessionIds: Array(String)})
    AND c.level = 1
    ${hasStart ? "AND start_time >= {startTime: DateTime64(9)}" : ""}
    ${hasEnd ? "AND start_time <= {endTime: DateTime64(9)}" : ""}
  GROUP BY sessionId, clusterId, clusterName, signalId
`;

/** Union of every trace's leaf clusters per session for one table page, name-sorted. */
export async function getSessionsClusters(
  input: z.infer<typeof GetSessionsClustersSchema>
): Promise<Record<string, TraceCluster[]>> {
  const { projectId, sessionIds, startTime, endTime } = GetSessionsClustersSchema.parse(input);

  const rows = await executeQuery<{ sessionId: string; clusterId: string; clusterName: string; signalId: string }>({
    projectId,
    query: buildQuery(!!startTime, !!endTime),
    parameters: { sessionIds, ...(startTime && { startTime }), ...(endTime && { endTime }) },
  });

  const result: Record<string, TraceCluster[]> = Object.fromEntries(sessionIds.map((id) => [id, []]));
  for (const row of rows) {
    (result[row.sessionId] ??= []).push({ id: row.clusterId, name: row.clusterName, signalId: row.signalId });
  }
  for (const clusters of Object.values(result)) clusters.sort((a, b) => a.name.localeCompare(b.name));
  return result;
}

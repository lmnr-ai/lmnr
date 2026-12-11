import { z } from "zod/v4";

import { executeQuery } from "@/lib/actions/sql";

export interface TraceCluster {
  id: string;
  name: string;
  signalId: string;
}

const CH_DATETIME = /^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}(\.\d+)?$/;
const UTC_ISO = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2}:\d{2}(?:\.\d+)?)Z$/;

/** ClickHouse's own `DateTime64` text, or anything `Date` parses (realtime rows carry ISO strings). */
export const chDateTime = z.string().transform((value, ctx) => {
  if (CH_DATETIME.test(value)) return value;
  // Rewritten by hand: `Date` keeps only milliseconds, and a truncated page bound drops the newest trace.
  const iso = UTC_ISO.exec(value);
  if (iso) return `${iso[1]} ${iso[2]}`;
  const date = new Date(value);
  if (isNaN(date.getTime())) {
    ctx.addIssue({ code: "custom", message: `Invalid timestamp: ${value}` });
    return z.NEVER;
  }
  return date.toISOString().replace("T", " ").replace("Z", "");
});

export const GetTracesClustersSchema = z.object({
  projectId: z.guid(),
  traceIds: z.array(z.guid()).min(1).max(100),
  // The page's start_time range. `traces.clusters` sits on the `traces` view, whose scan is bounded by start_time.
  startTime: chDateTime.optional(),
  endTime: chDateTime.optional(),
});

// L1 only, matching the trace view's signal panel: ancestors are coarser groupings of the same events.
const buildQuery = (bounded: boolean) => `
  SELECT traces.id AS traceId, c.id AS clusterId, c.name AS clusterName, c.signal_id AS signalId
  FROM traces
  ARRAY JOIN clusters AS c
  WHERE traces.id IN ({traceIds: Array(UUID)})
    AND c.level = 1
    ${bounded ? "AND start_time >= {startTime: DateTime64(9)} AND start_time <= {endTime: DateTime64(9)}" : ""}
`;

/** Leaf clusters per trace for one table page, name-sorted so the chips stay stable. */
export async function getTracesClusters(
  input: z.infer<typeof GetTracesClustersSchema>
): Promise<Record<string, TraceCluster[]>> {
  const { projectId, traceIds, startTime, endTime } = GetTracesClustersSchema.parse(input);
  const bounded = !!startTime && !!endTime;

  const rows = await executeQuery<{ traceId: string; clusterId: string; clusterName: string; signalId: string }>({
    projectId,
    query: buildQuery(bounded),
    parameters: { traceIds, ...(bounded && { startTime, endTime }) },
  });

  const result: Record<string, TraceCluster[]> = Object.fromEntries(traceIds.map((id) => [id, []]));
  for (const row of rows) {
    const clusters = (result[row.traceId] ??= []);
    if (!clusters.some((c) => c.id === row.clusterId)) {
      clusters.push({ id: row.clusterId, name: row.clusterName, signalId: row.signalId });
    }
  }
  for (const clusters of Object.values(result)) clusters.sort((a, b) => a.name.localeCompare(b.name));
  return result;
}

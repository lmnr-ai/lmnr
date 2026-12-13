import { useParams } from "next/navigation";
import useSWR, { type ScopedMutator } from "swr";

import { type TraceCluster } from "@/lib/actions/traces/clusters";
import { fetchApi } from "@/lib/api/fetch-api";
import { type TraceRow } from "@/lib/traces/types";

export const traceClustersKey = (projectId: string, traceId: string) =>
  `/api/projects/${projectId}/traces/${traceId}/clusters`;

/**
 * One request per table page instead of one per row: fetch every loaded trace's clusters and write each into its
 * row's SWR key. Returns the error message, if any, for the caller to surface.
 */
export async function prefetchTraceClusters(
  projectId: string,
  rows: Pick<TraceRow, "id" | "startTime">[],
  mutate: ScopedMutator
): Promise<string | null> {
  if (rows.length === 0) return null;
  const startTimes = rows.map((r) => r.startTime).filter(Boolean);
  const bounds =
    startTimes.length === rows.length
      ? {
          startTime: startTimes.reduce((a, b) => (a < b ? a : b)),
          endTime: startTimes.reduce((a, b) => (a > b ? a : b)),
        }
      : {};

  const { data, error } = await fetchApi<Record<string, TraceCluster[]>>(`/api/projects/${projectId}/traces/clusters`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ traceIds: rows.map((r) => r.id), ...bounds }),
  });
  if (data === null) return error;

  for (const row of rows) {
    void mutate(traceClustersKey(projectId, row.id), data[row.id] ?? [], { revalidate: false });
  }
  return null;
}

/** Cache-only: the table page's batch fetch fills this key, so a row never fetches on its own. */
export const useTraceClusters = (traceId: string) => {
  const { projectId } = useParams();
  return useSWR<TraceCluster[]>(traceClustersKey(String(projectId), traceId), null);
};

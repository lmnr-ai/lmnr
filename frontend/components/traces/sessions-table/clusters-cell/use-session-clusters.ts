import { useParams } from "next/navigation";
import useSWR, { type ScopedMutator } from "swr";

import { type TraceCluster } from "@/lib/actions/traces/clusters";
import { fetchApi } from "@/lib/api/fetch-api";
import { type SessionRow } from "@/lib/traces/types";

const sessionClustersKey = (projectId: string, sessionId: string) =>
  `/api/projects/${projectId}/sessions/${encodeURIComponent(sessionId)}/clusters`;

const isValidTime = (value: string | undefined): value is string => !!value && new Date(value).getTime() > 0;

/**
 * One request per table page: fetch every loaded session's clusters and write each into its row's SWR key.
 * `rangeEnd` is the table's custom end date; a relative range ends now, which needs no bound.
 */
export async function prefetchSessionClusters(
  projectId: string,
  rows: Pick<SessionRow, "sessionId" | "startTime">[],
  mutate: ScopedMutator,
  rangeEnd: string | null
): Promise<string | null> {
  if (rows.length === 0) return null;
  const starts = rows.map((r) => r.startTime);
  const bounds = {
    ...(starts.every(isValidTime) && { startTime: starts.reduce((a, b) => (a < b ? a : b)) }),
    ...(rangeEnd && { endTime: rangeEnd }),
  };

  const { data, error } = await fetchApi<Record<string, TraceCluster[]>>(
    `/api/projects/${projectId}/sessions/clusters`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ sessionIds: rows.map((r) => r.sessionId), ...bounds }),
    }
  );
  if (data === null) return error;

  for (const row of rows) {
    void mutate(sessionClustersKey(projectId, row.sessionId), data[row.sessionId] ?? [], { revalidate: false });
  }
  return null;
}

/** Cache-only: the table page's batch fetch fills this key. */
export const useSessionClusters = (sessionId: string) => {
  const { projectId } = useParams();
  return useSWR<TraceCluster[]>(sessionClustersKey(String(projectId), sessionId), null);
};

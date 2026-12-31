"use client";

import ClustersCell from "@/components/traces/traces-table/clusters-cell";

import { useSessionClusters } from "./use-session-clusters";

/** Clusters of any trace in the session. */
export default function SessionClustersCell({ sessionId }: { sessionId: string }) {
  const { data } = useSessionClusters(sessionId);
  return <ClustersCell clusters={data} />;
}

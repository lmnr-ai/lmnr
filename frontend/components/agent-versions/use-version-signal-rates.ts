import { useMemo } from "react";
import useSWR from "swr";

import { type AgentSignalRates } from "@/lib/actions/agents";
import { swrFetcher } from "@/lib/api/fetch-api";

export interface VersionSignalRate {
  name: string;
  traces: number;
  events: number;
}

/** The shown signal's rate per version id, over each version's whole lifetime, regardless of the chart's range. */
export function useVersionSignalRates(projectId: string, agentId: string): Map<string, VersionSignalRate> {
  const { data } = useSWR<AgentSignalRates>(`/api/projects/${projectId}/agents/${agentId}/signal-rates`, swrFetcher);

  return useMemo(() => {
    const signal = data?.signal;
    if (!signal) return new Map();
    return new Map(data.items.map((item) => [item.versionId, { name: signal.name, ...item }]));
  }, [data]);
}

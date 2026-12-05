import { useSearchParams } from "next/navigation";
import { useMemo } from "react";
import useSWR from "swr";

import { type AgentSignalRates } from "@/lib/actions/agents";
import { swrFetcher } from "@/lib/api/fetch-api";

import { DEFAULT_PAST_HOURS } from "./utils";

export interface VersionSignalRate {
  name: string;
  traces: number;
  events: number;
}

/** The shown signal's rate per version id, over the URL's time range like the traces chart. */
export function useVersionSignalRates(projectId: string, agentId: string): Map<string, VersionSignalRate> {
  const searchParams = useSearchParams();
  const startDate = searchParams.get("startDate");
  const endDate = searchParams.get("endDate");
  const pastHours = searchParams.get("pastHours") ?? (startDate && endDate ? null : DEFAULT_PAST_HOURS);
  const query = new URLSearchParams(pastHours ? { pastHours } : { startDate: startDate!, endDate: endDate! });

  const { data } = useSWR<AgentSignalRates>(
    `/api/projects/${projectId}/agents/${agentId}/signal-rates?${query.toString()}`,
    swrFetcher,
    { keepPreviousData: true }
  );

  return useMemo(() => {
    const signal = data?.signal;
    if (!signal) return new Map();
    return new Map(data.items.map((item) => [item.versionId, { name: signal.name, ...item }]));
  }, [data]);
}

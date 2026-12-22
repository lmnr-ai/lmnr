import useSWR from "swr";

import { type GroupRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { useTraceUrl } from "@/components/traces/trace-view/trajectory/use-opened-content";
import { fetchApi, HEAVY_READ_SWR_OPTIONS } from "@/lib/api/fetch-api";

/**
 * A name for a subagent whose call has no description, made from its system prompt as in the transcript: undefined
 * while it loads, null without one. Subagents with the same prompt share the request.
 */
export const useAgentName = ({ call, promptHash, group }: GroupRow) => {
  const url = useTraceUrl();
  const spanId = group.firstLlmSpanId;
  const key = url && spanId && promptHash && !call?.item.description ? [`${url}/spans/previews`, promptHash] : null;
  const { data, error } = useSWR(
    key,
    async ([forUrl, hash]) => {
      const result = await fetchApi<{ agentNames?: Record<string, string | null> }>(forUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ spanIds: [], spanTypes: {}, promptHashes: { [spanId!]: hash } }),
      });
      if (result.error !== null) throw new Error(result.error);
      return Object.values(result.data.agentNames ?? {})[0] ?? null;
    },
    { ...HEAVY_READ_SWR_OPTIONS, revalidateIfStale: false }
  );
  return key && !error ? data : null;
};

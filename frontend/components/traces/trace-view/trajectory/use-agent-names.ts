import { useParams } from "next/navigation";
import { useCallback, useMemo } from "react";
import useSWR from "swr";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { fetchApi, HEAVY_READ_SWR_OPTIONS } from "@/lib/api/fetch-api";

type AgentNames = Record<string, string | null>;

/**
 * Names for the subagents whose call came without a description, made from their system prompts as in the transcript.
 * Returns a row's name: undefined while it loads, null without one.
 */
export const useAgentNames = (
  traceId: string | undefined,
  rows: ViewRow[],
  spansById: Map<string, TraceViewSpan>,
  isShared: boolean
) => {
  const { projectId } = useParams<{ projectId?: string }>();
  const promptHashes = useMemo(() => {
    const hashes: Record<string, string> = {};
    for (const row of rows) {
      if (row.type !== "group" || row.call?.item.description || !row.group.firstLlmSpanId) continue;
      const hash = spansById.get(row.group.firstLlmSpanId)?.attributes?.["lmnr.span.prompt_hash"];
      if (hash) hashes[row.group.firstLlmSpanId] = hash;
    }
    return hashes;
  }, [rows, spansById]);

  const base = isShared ? "/api/shared" : `/api/projects/${projectId}`;
  const url = `${base}/traces/${traceId}/trajectory/previews`;
  const { data, error } = useSWR(
    traceId && Object.keys(promptHashes).length > 0 ? ["agent-names", url, promptHashes] : null,
    async ([, forUrl, hashes]) => {
      const result = await fetchApi<{ agentNames?: AgentNames }>(forUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ steps: [], promptHashes: hashes }),
      });
      if (result.error !== null) throw new Error(result.error);
      return result.data.agentNames ?? {};
    },
    { ...HEAVY_READ_SWR_OPTIONS, revalidateIfStale: false, keepPreviousData: true }
  );

  return useCallback(
    (row: ViewRow) => {
      const spanId = row.type === "group" ? row.group.firstLlmSpanId : null;
      if (!spanId || !(spanId in promptHashes)) return null;
      return data ? (data[spanId] ?? null) : error ? null : undefined;
    },
    [promptHashes, data, error]
  );
};

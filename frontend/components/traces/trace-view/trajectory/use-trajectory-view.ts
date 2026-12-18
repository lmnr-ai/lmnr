import { useParams } from "next/navigation";
import { useEffect, useRef } from "react";
import useSWR from "swr";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { useTrajectoryRequest } from "@/components/traces/trace-view/transcript/use-transcript-trajectory";
import { fetchApi } from "@/lib/api/fetch-api";
import { track } from "@/lib/posthog";
import { type TrajectoryItem, type TrajectoryView } from "@/lib/traces/trajectory-view";

/**
 * The trajectory view's rows, refetched when the trace's LLM or TOOL spans change (a live trace finishes another one,
 * or a search narrows them). Inactive until the spans load, and for a trace with no finished LLM call.
 */
export const useTrajectoryView = (
  traceId: string | undefined,
  spans: TraceViewSpan[],
  isSpansLoading: boolean,
  isShared = false
) => {
  const { projectId } = useParams<{ projectId: string }>();
  const { body, spanSet } = useTrajectoryRequest(spans);

  // The shared page has no project in its URL; its route finds the project from the share.
  const url = isShared
    ? `/api/shared/traces/${traceId}/trajectory/view`
    : `/api/projects/${projectId}/traces/${traceId}/trajectory/view`;
  const active = !!traceId && (isShared || !!projectId) && !isSpansLoading && body.llmSpans.length > 0;
  const { data, error, isLoading } = useSWR(
    active ? ["trajectory-view", url, traceId, spanSet] : null,
    async ([, forUrl, forTrace]) => {
      const result = await fetchApi<TrajectoryView>(forUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      if (result.error !== null) throw new Error(result.error);
      return { traceId: forTrace, items: result.data.items };
    },
    { keepPreviousData: true, revalidateOnFocus: false }
  );

  // keepPreviousData spans a live trace's refetches; another trace's rows are never shown.
  const items = data && data.traceId === traceId ? data.items : undefined;
  return { items, error: error as Error | undefined, isLoading: active && !items && (isLoading || !error), active };
};

/** Records one `trajectory_viewed` per trace, once its rows have loaded. */
export const useTrackTrajectoryViewed = (
  traceId: string | undefined,
  items: TrajectoryItem[] | undefined,
  isShared: boolean
) => {
  const trackedTraceIdRef = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!traceId || !items || trackedTraceIdRef.current === traceId) return;
    trackedTraceIdRef.current = traceId;
    const toolCalls = items.filter((item) => item.kind === "tool").length;
    track("traces", "trajectory_viewed", { item_count: items.length, tool_call_count: toolCalls, is_shared: isShared });
  }, [traceId, items, isShared]);
};

import { useParams } from "next/navigation";
import { useMemo } from "react";
import useSWR from "swr";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { swrFetcher } from "@/lib/api/fetch-api";
import {
  isTrajectoryIncomplete,
  parseTrajectory,
  type TrajectoryElement,
  type TrajectoryMessage,
} from "@/lib/traces/trajectory";

const isFinishedLlmSpan = (span: TraceViewSpan) =>
  (span.spanType === "LLM" || span.spanType === "CACHED") && !span.pending;

/**
 * The trace's trajectory, refetched when a live trace finishes another LLM call. Waits for the spans (the store starts
 * empty and not loading), so it does not fetch once before they load and again after. Used by the tab and by its
 * transcript button, which share one request through the SWR key.
 */
export const useTrajectory = (traceId: string | undefined, spans: TraceViewSpan[], spansLoading: boolean) => {
  const { projectId } = useParams<{ projectId: string }>();
  const llmCalls = useMemo(() => spans.filter(isFinishedLlmSpan).length, [spans]);

  const enabled = !!traceId && !!projectId && spans.length > 0 && !spansLoading;
  const { data, error } = useSWR(
    enabled ? [`/api/projects/${projectId}/traces/${traceId}/trajectory`, traceId, llmCalls] : null,
    async ([url, forTrace]) => ({ traceId: forTrace, elements: await swrFetcher<TrajectoryElement[]>(url) }),
    { keepPreviousData: true, revalidateOnFocus: false }
  );

  // keepPreviousData spans a live trace's refetches; another trace's data is never shown.
  const current = data?.traceId === traceId ? data : undefined;
  const messages = useMemo<TrajectoryMessage[]>(() => (current ? parseTrajectory(current.elements) : []), [current]);
  const incomplete = !!error || (!!current && isTrajectoryIncomplete(messages, llmCalls));
  return { messages, error: error as Error | undefined, isLoading: enabled && !current && !error, incomplete };
};

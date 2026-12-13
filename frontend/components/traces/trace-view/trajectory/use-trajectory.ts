import { useParams } from "next/navigation";
import { useMemo } from "react";
import useSWR from "swr";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { swrFetcher } from "@/lib/api/fetch-api";
import { parseTrajectory, type TrajectoryElement, type TrajectoryMessage } from "@/lib/traces/trajectory";

const isFinishedLlmSpan = (span: TraceViewSpan) =>
  (span.spanType === "LLM" || span.spanType === "CACHED") && !span.pending;

/**
 * The trace's trajectory, refetched when a live trace finishes another LLM call. Waits for the spans (the store starts
 * empty and not loading), so it does not fetch once before they load and again after.
 */
export const useTrajectory = (traceId: string | undefined, spans: TraceViewSpan[], spansLoading: boolean) => {
  const { projectId } = useParams<{ projectId: string }>();
  const llmCalls = useMemo(() => spans.filter(isFinishedLlmSpan).length, [spans]);

  const { data, error, isLoading } = useSWR(
    traceId && projectId && spans.length > 0 && !spansLoading
      ? [`/api/projects/${projectId}/traces/${traceId}/trajectory`, llmCalls]
      : null,
    ([url]) => swrFetcher<TrajectoryElement[]>(url),
    { keepPreviousData: true, revalidateOnFocus: false }
  );

  const messages = useMemo<TrajectoryMessage[]>(() => (data ? parseTrajectory(data) : []), [data]);
  return { messages, error: error as Error | undefined, isLoading: isLoading && !data };
};

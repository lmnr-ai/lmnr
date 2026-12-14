import { useParams } from "next/navigation";
import { useMemo } from "react";
import useSWR from "swr";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { fetchApi } from "@/lib/api/fetch-api";
import { type TrajectoryLlmSpan, type TrajectoryToolSpan, type TranscriptTrajectory } from "@/lib/traces/trajectory";

const startTimeOf = (span: TraceViewSpan) => {
  const time = Date.parse(span.startTime);
  return Number.isFinite(time) ? time : 0;
};

const toolCallId = (span: TraceViewSpan): string | undefined =>
  span.attributes?.["gen_ai.tool.call.id"] ?? span.attributes?.["ai.toolCall.id"] ?? undefined;

/**
 * The transcript's previews read from the trajectory, refetched when a live trace finishes another LLM or TOOL span.
 * Waits for the spans (the store starts empty and not loading), so it does not fetch once before they load and again
 * after. The transcript and its tree button share one request through the SWR key.
 */
export const useTranscriptTrajectory = (
  traceId: string | undefined,
  spans: TraceViewSpan[],
  isSpansLoading: boolean,
  isShared = false
) => {
  const { projectId } = useParams<{ projectId: string }>();
  const body = useMemo(() => {
    const llmSpans: TrajectoryLlmSpan[] = [];
    const toolSpans: TrajectoryToolSpan[] = [];
    for (const span of spans) {
      if (span.pending) continue;
      const base = { spanId: span.spanId, name: span.name, startTime: startTimeOf(span) };
      if (span.spanType === "LLM" || span.spanType === "CACHED") llmSpans.push(base);
      else if (span.spanType === "TOOL") toolSpans.push({ ...base, callId: toolCallId(span) });
    }
    return { llmSpans, toolSpans };
  }, [spans]);

  // The shared page has no project in its URL; its route finds the project from the share.
  const url = isShared
    ? `/api/shared/traces/${traceId}/trajectory`
    : `/api/projects/${projectId}/traces/${traceId}/trajectory`;
  const active = !!traceId && (isShared || !!projectId) && !isSpansLoading && body.llmSpans.length > 0;
  const { data, error, isValidating } = useSWR(
    active ? ["transcript-trajectory", url, traceId, body.llmSpans.length, body.toolSpans.length] : null,
    async ([, forUrl, forTrace]) => {
      const result = await fetchApi<TranscriptTrajectory>(forUrl, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      if (result.error !== null) throw new Error(result.error);
      return { traceId: forTrace, trajectory: result.data };
    },
    { keepPreviousData: true, revalidateOnFocus: false }
  );

  // keepPreviousData spans a live trace's refetches; another trace's data is never shown.
  const trajectory = data && data.traceId === traceId ? data.trajectory : undefined;
  return {
    trajectory,
    /** Which spans the trajectory covers is unknown until the request settles. */
    isPending: active && (isValidating || (!trajectory && !error)),
    /** The trace made LLM calls, but the trajectory holds none of their outputs. */
    isEmpty: active && !!trajectory && Object.keys(trajectory.previews).length === 0,
  };
};

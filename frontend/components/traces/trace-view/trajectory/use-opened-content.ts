import { useParams } from "next/navigation";
import { useEffect, useEffectEvent } from "react";
import useSWR from "swr";

import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { type MessageContent } from "@/lib/actions/traces/message-content";
import { HEAVY_READ_SWR_OPTIONS, swrFetcher } from "@/lib/api/fetch-api";
import { type TrajectoryToolItem } from "@/lib/traces/trajectory-view";

/** The open trace's API. The shared page has no project in its URL; its routes find the project from the share. */
export const useTraceUrl = () => {
  const { projectId } = useParams<{ projectId?: string }>();
  const traceId = useTraceViewBaseStore((state) => state.trace?.id);
  return traceId && `${projectId ? `/api/projects/${projectId}` : "/api/shared"}/traces/${traceId}`;
};

/** Loads what a row only carries the start or the size of. */
const useOpenedContent = <T>(path: "message" | "output", params: Record<string, string | number | undefined>) => {
  const url = useTraceUrl();
  const query = new URLSearchParams(
    Object.entries(params).flatMap(([name, value]) => (value === undefined ? [] : [[name, String(value)]]))
  );
  return useSWR<T, Error>(url ? `${url}/trajectory/${path}?${query}` : null, swrFetcher, {
    ...HEAVY_READ_SWR_OPTIONS,
    revalidateIfStale: false,
  });
};

/** A message in full; its parts share the request. Without a `position`, the span's output. */
export const useMessageContent = (spanId: string, position?: number) =>
  useOpenedContent<MessageContent>("message", { spanId, position });

/** A call's output, null while it has none. */
export const useToolOutput = (item: TrajectoryToolItem) => {
  const result = useOpenedContent<{ output: string | null }>("output", { spanId: item.spanId, callId: item.callId });
  const lookAgain = useEffectEvent(() => {
    if (result.data?.output === null) void result.mutate();
  });
  // A live trace's rows load again as it goes on, each time as new items: the call may have finished since.
  useEffect(() => lookAgain(), [item]);
  return result;
};

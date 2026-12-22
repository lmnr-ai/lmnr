import { useParams } from "next/navigation";
import useSWR from "swr";

import { useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { type MessageContent } from "@/lib/actions/traces/message-content";
import { HEAVY_READ_SWR_OPTIONS, swrFetcher } from "@/lib/api/fetch-api";
import { type TrajectoryToolItem } from "@/lib/traces/trajectory-view";

/** Loads a part of the open trace that its rows only carry the start or the size of. */
const useOpenedContent = <T>(path: "message" | "output", params: Record<string, string | number | undefined>) => {
  // The shared page has no project in its URL; its route finds the project from the share.
  const { projectId } = useParams<{ projectId?: string }>();
  const traceId = useTraceViewBaseStore((state) => state.trace?.id);
  const base = projectId ? `/api/projects/${projectId}` : "/api/shared";
  const query = new URLSearchParams(
    Object.entries(params).flatMap(([name, value]) => (value === undefined ? [] : [[name, String(value)]]))
  );
  return useSWR<T, Error>(traceId ? `${base}/traces/${traceId}/trajectory/${path}?${query}` : null, swrFetcher, {
    ...HEAVY_READ_SWR_OPTIONS,
    revalidateIfStale: false,
  });
};

/** A message in full; its parts share the request. Without a `position`, the span's output. */
export const useMessageContent = (spanId: string, position?: number) =>
  useOpenedContent<MessageContent>("message", { spanId, position });

/** A call's output. */
export const useToolOutput = ({ spanId, callId }: TrajectoryToolItem) =>
  useOpenedContent<{ output: string | null }>("output", { spanId, callId });

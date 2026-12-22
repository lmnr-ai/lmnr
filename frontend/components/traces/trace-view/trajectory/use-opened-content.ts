import { useParams } from "next/navigation";
import { useEffect, useRef } from "react";
import useSWR, { preload, useSWRConfig } from "swr";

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

/** What opening a row loads, as a path under the trace's trajectory: the row only has the start or the size of it. */
const pathTo = (resource: "message" | "output", params: Record<string, string | number | undefined>) =>
  `${resource}?${new URLSearchParams(
    Object.entries(params).flatMap(([name, value]) => (value === undefined ? [] : [[name, String(value)]]))
  )}`;

/** A message in full; its parts share the request. Without a `position`, the span's output. */
export const messagePath = (spanId: string, position?: number) => pathTo("message", { spanId, position });

/** A call's output. */
export const outputPath = ({ spanId, callId }: TrajectoryToolItem) => pathTo("output", { spanId, callId });

const useOpenedContent = <T>(path: string) => {
  const url = useTraceUrl();
  return useSWR<T, Error>(url ? `${url}/trajectory/${path}` : null, swrFetcher, {
    ...HEAVY_READ_SWR_OPTIONS,
    revalidateIfStale: false,
  });
};

export const useMessageContent = (spanId: string, position?: number) =>
  useOpenedContent<MessageContent>(messagePath(spanId, position));

export const useToolOutput = (item: TrajectoryToolItem) =>
  useOpenedContent<{ output: string | null }>(outputPath(item));

// Long enough that crossing the list on the way to a row loads nothing.
const HOVER_DELAY_MS = 65;

/** Props that load what opening a row needs once the pointer rests on it, so it opens with its content. */
export const useLoadOnHover = (...paths: string[]) => {
  const url = useTraceUrl();
  const { cache } = useSWRConfig();
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const load = () => {
    for (const path of paths) {
      const key = `${url}/trajectory/${path}`;
      // A failure shows when the row opens and asks for it.
      if (!cache.get(key)) preload(key, swrFetcher).catch(() => {});
    }
  };
  return {
    onMouseEnter: () => {
      if (url && paths.length > 0) timer.current = setTimeout(load, HOVER_DELAY_MS);
    },
    onMouseLeave: () => clearTimeout(timer.current),
  };
};

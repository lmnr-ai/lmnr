import { type Virtualizer } from "@tanstack/react-virtual";
import { useParams } from "next/navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { previewRequestsOf, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";
import { type TrajectoryPreviewRequest } from "@/lib/traces/trajectory";

const NO_PREVIEWS: Record<string, string> = {};

/**
 * The rendered text of the structured outputs on screen, batched like the transcript's span previews: `request` queues
 * each output once, sends them after a short debounce, and keeps the results for the trace.
 */
export const useTrajectoryPreviews = (traceId: string | undefined, isShared = false, debounceMs = 150) => {
  const { projectId } = useParams<{ projectId: string }>();
  const { toast } = useToast();
  // Tagged with its trace, so another trace's text is never shown and switching needs no reset render.
  const [loaded, setLoaded] = useState<{ traceId?: string; previews: Record<string, string> }>({ previews: {} });
  // Spans requested for this trace, and the batch waiting to go.
  const requested = useRef(new Set<string>());
  const queue = useRef(new Map<string, TrajectoryPreviewRequest>());
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (timer.current) clearTimeout(timer.current);
    requested.current.clear();
    queue.current.clear();
  }, [traceId]);

  const runFetch = useCallback(async () => {
    const batch = [...queue.current.values()];
    queue.current.clear();
    if (!traceId || batch.length === 0) return;
    const url = isShared
      ? `/api/shared/traces/${traceId}/trajectory/previews`
      : `/api/projects/${projectId}/traces/${traceId}/trajectory/previews`;
    const result = await fetchApi<{ previews: Record<string, string> }>(url, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ steps: batch }),
    });
    if (result.error !== null) {
      toast({ variant: "destructive", title: "Error", description: result.error });
    }
    const received = result.error === null ? result.data.previews : {};
    setLoaded((prev) => {
      const next = prev.traceId === traceId ? { ...prev.previews } : {};
      for (const request of batch) {
        if (received[request.spanId]) next[request.spanId] = received[request.spanId];
      }
      return { traceId, previews: next };
    });
  }, [traceId, projectId, isShared, toast]);

  const request = useCallback(
    (requests: TrajectoryPreviewRequest[]) => {
      let queued = false;
      for (const request of requests) {
        if (requested.current.has(request.spanId)) continue;
        requested.current.add(request.spanId);
        queue.current.set(request.spanId, request);
        queued = true;
      }
      if (!queued) return;
      if (timer.current) clearTimeout(timer.current);
      timer.current = setTimeout(runFetch, debounceMs);
    },
    [runFetch, debounceMs]
  );

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    []
  );

  return { previews: loaded.traceId === traceId ? loaded.previews : NO_PREVIEWS, request };
};

/** Requests previews for the rows the virtualizer renders: the screen and its overscan. */
export const useOnScreenPreviews = (
  virtualizer: Virtualizer<HTMLDivElement, Element>,
  rows: ViewRow[],
  spansById: Map<string, TraceViewSpan>,
  request: (requests: TrajectoryPreviewRequest[]) => void
) => {
  const onScreen = virtualizer
    .getVirtualItems()
    .map((item) => item.index)
    .join(",");
  const requests = useMemo(
    () =>
      previewRequestsOf(
        onScreen ? onScreen.split(",").flatMap((index) => rows[Number(index)] ?? []) : [],
        (spanId) => spansById.get(spanId)?.name
      ),
    [onScreen, rows, spansById]
  );
  useEffect(() => request(requests), [request, requests]);
};

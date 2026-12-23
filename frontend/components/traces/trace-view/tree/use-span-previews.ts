import { useEffect, useEffectEvent, useRef, useState } from "react";

import { type TraceViewTrace } from "@/components/traces/trace-view/store/base";
import { fetchSpanPreviewsForTrace } from "@/components/traces/trace-view/transcript/fetch-span-previews";
import { useToast } from "@/lib/hooks/use-toast";

const DEBOUNCE_MS = 150;

interface SpanPreviewsParams {
  projectId?: string;
  trace?: TraceViewTrace;
  /** The spans on screen. Each is asked for once, batched behind a debounce. */
  spanIds: string[];
  spanTypes: Record<string, string>;
  isShared: boolean;
}

/** Previews of the spans on screen, by span id: null without one, missing while it loads. */
export const useSpanPreviews = ({ projectId, trace, spanIds, spanTypes, isShared }: SpanPreviewsParams) => {
  const { toast } = useToast();
  const [previews, setPreviews] = useState<Record<string, string | null>>({});
  const requested = useRef(new Set<string>());
  const pending = useRef(new Set<string>());
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const load = useEffectEvent(async () => {
    if (!trace) return;
    const batch = [...pending.current];
    pending.current.clear();
    let loaded: Record<string, string | null> = {};
    try {
      const { id: traceId, startTime } = trace;
      const result = await fetchSpanPreviewsForTrace({
        projectId,
        traceId,
        startTime,
        // A live trace can already show spans past the end it was loaded with.
        endTime: new Date(Math.max(Date.parse(trace.endTime), Date.now())).toISOString(),
        spanIds: batch,
        spanTypes,
        isShared,
      });
      loaded = result.previews;
    } catch (error) {
      const description = error instanceof Error ? error.message : "Failed to fetch span previews.";
      toast({ variant: "destructive", title: "Error", description });
    }
    setPreviews((prev) => ({ ...prev, ...Object.fromEntries(batch.map((id) => [id, loaded[id] ?? null])) }));
  });

  const hasTrace = !!trace;
  useEffect(() => {
    const added = spanIds.filter((id) => !requested.current.has(id));
    // Only new spans restart the wait: a live trace re-renders all the time.
    if (!hasTrace || added.length === 0) return;
    for (const id of added) {
      requested.current.add(id);
      pending.current.add(id);
    }
    clearTimeout(timer.current);
    timer.current = setTimeout(() => void load(), DEBOUNCE_MS);
  }, [spanIds, hasTrace]);

  return previews;
};

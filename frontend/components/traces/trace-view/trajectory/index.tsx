import { useVirtualizer } from "@tanstack/react-virtual";
import { times } from "lodash";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { shallow } from "zustand/shallow";

import { buildToolNameMap } from "@/components/traces/span-view/messages";
import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { computeSubagentGroups } from "@/components/traces/trace-view/store/utils";
import SwitchToTranscript from "@/components/traces/trace-view/trajectory/switch-to-transcript";
import TrajectoryRowView from "@/components/traces/trace-view/trajectory/trajectory-row";
import { useTrajectory } from "@/components/traces/trace-view/trajectory/use-trajectory";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";
import { buildTrajectoryRows, type TrajectorySpanGroup } from "@/lib/traces/trajectory";
import { cn } from "@/lib/utils";

const NOTICE = "Every LLM message once, in the order the model first saw it, as your instrumentation sent it.";

interface TrajectoryProps {
  onSpanSelect: (span?: TraceViewSpan) => void;
}

const Trajectory = ({ onSpanSelect }: TrajectoryProps) => {
  const scrollRef = useRef<HTMLDivElement>(null);
  const { trace, spans, isSpansLoading } = useTraceViewBaseStore(
    (state) => ({ trace: state.trace, spans: state.spans, isSpansLoading: state.isSpansLoading }),
    shallow
  );
  const { messages, error, isLoading } = useTrajectory(trace?.id, spans, isSpansLoading);
  const [showHistory, setShowHistory] = useState(false);

  const spansById = useMemo(() => new Map(spans.map((s) => [s.spanId, s])), [spans]);

  const spanGroups = useMemo(() => {
    const groups = new Map<string, TrajectorySpanGroup>();
    for (const group of computeSubagentGroups(spans)) {
      const name = spansById.get(group.toolSpanId)?.name ?? "subagent";
      for (const spanId of group.spanIds) groups.set(spanId, { groupId: group.groupId, name });
    }
    return groups;
  }, [spans, spansById]);

  const rows = useMemo(
    () => buildTrajectoryRows(messages, spanGroups, showHistory),
    [messages, spanGroups, showHistory]
  );

  // Tool results name their tool from a call made in an earlier segment, often an earlier span.
  const toolNameMap = useMemo(() => {
    const map = new Map<string, string>();
    const seen = new Set<unknown>();
    for (const row of rows) {
      if (row.kind !== "message" || seen.has(row.segment)) continue;
      seen.add(row.segment);
      for (const [id, name] of buildToolNameMap(row.segment)) map.set(id, name);
    }
    return map;
  }, [rows]);

  const trackedTraceIdRef = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!trace?.id || messages.length === 0 || trackedTraceIdRef.current === trace.id) return;
    trackedTraceIdRef.current = trace.id;
    track("traces", "trajectory_viewed", { message_count: messages.length });
  }, [trace?.id, messages.length]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 160,
    overscan: 6,
    paddingStart: 12,
    paddingEnd: 64,
    getItemKey: (index) => rows[index].key,
  });

  const handleOpenSpan = useCallback(
    (spanId: string) => {
      const span = spansById.get(spanId);
      if (span) onSpanSelect(span);
    },
    [spansById, onSpanSelect]
  );
  const toggleHistory = useCallback(() => setShowHistory((shown) => !shown), []);

  if (isLoading || isSpansLoading) {
    return (
      <div className="flex flex-1 flex-col">
        {times(3, (i) => (
          <div key={i} className="flex w-full flex-col gap-2 px-3 py-2">
            <Skeleton className="h-6 w-full" />
            <Skeleton className="h-40 w-full" />
          </div>
        ))}
      </div>
    );
  }

  if (error || rows.length === 0) {
    return (
      <div className="flex flex-1 flex-col">
        <SwitchToTranscript message={NOTICE} />
        <div className="flex flex-1 items-center justify-center p-8 text-center text-base text-secondary-foreground">
          {error ? `Failed to load the trajectory: ${error.message}` : "This trace has no LLM messages."}
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full w-full flex-1 flex-col overflow-hidden">
      <SwitchToTranscript message={NOTICE} />
      <div
        ref={scrollRef}
        className="styled-scrollbar relative grow overflow-x-hidden"
        style={{ overflowY: "auto", contain: "strict", overflowAnchor: "none" }}
      >
        <div style={{ height: virtualizer.getTotalSize(), width: "100%", position: "relative" }}>
          {virtualizer.getVirtualItems().map((item) => {
            const row = rows[item.index];
            return (
              <div
                key={item.key}
                data-index={item.index}
                ref={virtualizer.measureElement}
                className={cn("absolute top-0 left-0 w-full px-3", row.kind === "history" ? "pb-3" : "pb-4")}
                style={{ transform: `translateY(${item.start}px)` }}
              >
                <TrajectoryRowView
                  row={row}
                  index={item.index}
                  toolNameMap={toolNameMap}
                  spanName={row.kind === "history" ? undefined : spansById.get(row.spanId)?.name}
                  onToggleHistory={toggleHistory}
                  onOpenSpan={handleOpenSpan}
                />
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
};

export default memo(Trajectory);

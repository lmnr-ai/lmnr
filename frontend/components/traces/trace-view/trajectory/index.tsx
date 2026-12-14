import { elementScroll, useVirtualizer } from "@tanstack/react-virtual";
import { times } from "lodash";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { shallow } from "zustand/shallow";

import { buildToolNameMap } from "@/components/traces/span-view/messages";
import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { type TranscriptListGroup } from "@/components/traces/trace-view/store/types";
import { buildTranscriptListEntries, computeSubagentGroups } from "@/components/traces/trace-view/store/utils";
import TrajectoryRowView from "@/components/traces/trace-view/trajectory/trajectory-row";
import { useTrajectory } from "@/components/traces/trace-view/trajectory/use-trajectory";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";
import { buildTrajectoryRows, type TrajectoryRow, type TrajectorySpanGroup } from "@/lib/traces/trajectory";
import { cn } from "@/lib/utils";

const NO_SELECTION = new Set<string>();

// Rows sit flush inside an open subagent card, so the card reads as one block.
const rowGap = (row: TrajectoryRow) => {
  if (row.kind === "history") return "pb-3";
  if (row.kind === "group") return row.expanded ? "pb-0" : "pb-4";
  return row.group && !row.groupEnd ? "pb-0" : "pb-4";
};

const estimateRowSize = (row: TrajectoryRow | undefined) => {
  if (row?.kind === "history") return 48;
  if (row?.kind === "group") return row.expanded ? 40 : 110;
  return 160;
};

interface TrajectoryProps {
  onSpanSelect: (span?: TraceViewSpan) => void;
}

const Trajectory = ({ onSpanSelect }: TrajectoryProps) => {
  const scrollRef = useRef<HTMLDivElement>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const { trace, spans, isSpansLoading, expandedGroups, toggleGroup } = useTraceViewBaseStore(
    (state) => ({
      trace: state.trace,
      spans: state.spans,
      isSpansLoading: state.isSpansLoading,
      // Shared with the transcript, so a subagent opened in one view is open in the other.
      expandedGroups: state.transcriptExpandedGroups,
      toggleGroup: state.toggleTranscriptGroup,
    }),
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

  // The transcript's subagent cards, for their stats.
  const transcriptGroups = useMemo(() => {
    const groups = new Map<string, TranscriptListGroup>();
    for (const entry of buildTranscriptListEntries(spans, NO_SELECTION)) {
      if (entry.type === "group") groups.set(entry.groupId, entry);
    }
    return groups;
  }, [spans]);

  const rows = useMemo(
    () => buildTrajectoryRows(messages, spanGroups, showHistory, expandedGroups),
    [messages, spanGroups, showHistory, expandedGroups]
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

  const estimateSize = useCallback((index: number) => estimateRowSize(rows[index]), [rows]);
  // Stable: a new function identity makes the virtualizer recompute every measurement.
  const getItemKey = useCallback((index: number) => rows[index]?.key ?? index, [rows]);
  // Set up as the span view's message list (`span-turn/use-anchored-virtualizer.ts`): rows move in the same tick as
  // the scroll corrections, and the container grows before a correction scrolls near its end.
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize,
    getItemKey,
    overscan: 10,
    paddingStart: 12,
    paddingEnd: 64,
    scrollToFn: (offset, options, instance) => {
      if (containerRef.current) containerRef.current.style.height = `${instance.getTotalSize()}px`;
      elementScroll(offset, options, instance);
    },
    directDomUpdates: true,
    directDomUpdatesMode: "position",
  });
  const setContainer = useCallback(
    (node: HTMLDivElement | null) => {
      containerRef.current = node;
      virtualizer.containerRef(node);
    },
    [virtualizer]
  );

  const handleOpenSpan = useCallback(
    (spanId: string) => {
      const span = spansById.get(spanId);
      if (span) onSpanSelect(span);
    },
    [spansById, onSpanSelect]
  );
  const toggleHistory = useCallback(() => setShowHistory((shown) => !shown), []);
  const handleToggleGroup = useCallback(
    (groupId: string) => {
      track("traces", "subagent_group_toggled", { expanded: !expandedGroups.has(groupId), view: "trajectory" });
      toggleGroup(groupId);
    },
    [expandedGroups, toggleGroup]
  );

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
      <div className="flex flex-1 items-center justify-center p-8 text-center text-base text-secondary-foreground">
        {error ? `Failed to load the trajectory: ${error.message}` : "No messages stored for this trace."}
      </div>
    );
  }

  return (
    <div className="flex h-full w-full flex-1 flex-col overflow-hidden">
      <div
        ref={scrollRef}
        className="styled-scrollbar relative grow overflow-x-hidden"
        style={{ overflowY: "auto", contain: "strict", overflowAnchor: "none" }}
      >
        <div ref={setContainer} className="relative w-full">
          {virtualizer.getVirtualItems().map((item) => {
            const row = rows[item.index];
            return (
              <div
                key={item.key}
                data-index={item.index}
                ref={virtualizer.measureElement}
                className={cn("absolute top-0 left-0 w-full px-3", rowGap(row))}
              >
                <TrajectoryRowView
                  row={row}
                  index={item.index}
                  toolNameMap={toolNameMap}
                  spanName={row.kind === "message" ? spansById.get(row.spanId)?.name : undefined}
                  transcriptGroup={row.kind === "group" ? transcriptGroups.get(row.group.groupId) : undefined}
                  onToggleHistory={toggleHistory}
                  onToggleGroup={handleToggleGroup}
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

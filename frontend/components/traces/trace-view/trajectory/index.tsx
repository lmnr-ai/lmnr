import { elementScroll, useVirtualizer } from "@tanstack/react-virtual";
import { times } from "lodash";
import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { shallow } from "zustand/shallow";

import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { type TranscriptListGroup } from "@/components/traces/trace-view/store/types";
import { buildTranscriptListEntries, computeSubagentGroups } from "@/components/traces/trace-view/store/utils";
import TrajectoryRowView from "@/components/traces/trace-view/trajectory/trajectory-row";
import { useTrajectory } from "@/components/traces/trace-view/trajectory/use-trajectory";
import {
  filterToViewport,
  useReportVisibleTimeRange,
} from "@/components/traces/trace-view/use-report-visible-time-range";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";
import {
  buildTrajectoryOutline,
  flattenTrajectory,
  type TrajectoryRow,
  type TrajectorySpanGroup,
  type TrajectoryToolSpan,
} from "@/lib/traces/trajectory";
import { cn } from "@/lib/utils";

const NO_SELECTION = new Set<string>();

// Spaced like the transcript: steps apart, rows of an open subagent card flush.
const rowGap = (row: TrajectoryRow, prev: TrajectoryRow | undefined) => {
  switch (row.kind) {
    case "history":
      return "pt-2 pb-1";
    case "input":
      return prev ? "pt-2" : undefined;
    case "group":
      return cn("pt-1", !row.expanded && "pb-1");
    case "user":
    case "step":
      if (row.group) return row.groupEnd ? "pb-1" : undefined;
      return prev && prev.kind !== "input" ? "pt-4" : undefined;
  }
};

const estimateRowSize = (row: TrajectoryRow | undefined) => {
  switch (row?.kind) {
    case "history":
      return 40;
    case "history-message":
      return 60;
    case "group":
      return row.expanded ? 44 : 120;
    case "input":
    case "user":
      return 90;
    case "step":
      return 40 + (row.text || row.reasoning ? 75 : 0) + 22 * row.toolCalls.length;
    default:
      return 80;
  }
};

const toolCallId = (span: TraceViewSpan): string | undefined =>
  span.attributes?.["gen_ai.tool.call.id"] ?? span.attributes?.["ai.toolCall.id"] ?? undefined;

interface TrajectoryProps {
  onSpanSelect: (span?: TraceViewSpan) => void;
}

const Trajectory = ({ onSpanSelect }: TrajectoryProps) => {
  const scrollRef = useRef<HTMLDivElement>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const { trace, spans, isSpansLoading, selectedSpanId, expandedGroups, toggleGroup, setScrollTimeRange } =
    useTraceViewBaseStore(
      (state) => ({
        trace: state.trace,
        spans: state.spans,
        isSpansLoading: state.isSpansLoading,
        selectedSpanId: state.selectedSpan?.spanId,
        // Shared with the transcript, so a subagent opened in one view is open in the other.
        expandedGroups: state.transcriptExpandedGroups,
        toggleGroup: state.toggleTranscriptGroup,
        setScrollTimeRange: state.setScrollTimeRange,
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
      for (const spanId of group.spanIds) {
        groups.set(spanId, { groupId: group.groupId, name, toolSpanId: group.toolSpanId });
      }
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

  const agentInput = trace?.agentInput ?? null;
  const outline = useMemo(() => {
    const toolSpans: TrajectoryToolSpan[] = spans
      .filter((s) => s.spanType === "TOOL")
      .map((s) => ({ spanId: s.spanId, name: s.name, callId: toolCallId(s), startTime: Date.parse(s.startTime) }))
      .sort((a, b) => a.startTime - b.startTime);
    const spanStartTimes = new Map(spans.map((s) => [s.spanId, Date.parse(s.startTime)]));
    return buildTrajectoryOutline(messages, { agentInput, spanGroups, toolSpans, spanStartTimes });
  }, [messages, agentInput, spanGroups, spans]);

  const rows = useMemo(
    () => flattenTrajectory(outline, showHistory, expandedGroups),
    [outline, showHistory, expandedGroups]
  );

  const trackedTraceIdRef = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!trace?.id || messages.length === 0 || trackedTraceIdRef.current === trace.id) return;
    trackedTraceIdRef.current = trace.id;
    track("traces", "trajectory_viewed", { message_count: messages.length, subagent_count: outline.groups.size });
  }, [trace?.id, messages.length, outline.groups.size]);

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

  // The row showing the selected span: its step, the tool call it ran, or its subagent's card.
  const selectedRowIndex = useMemo(() => {
    if (!selectedSpanId) return -1;
    const index = rows.findIndex(
      (row) =>
        row.kind === "step" &&
        (row.spanId === selectedSpanId || row.toolCalls.some((call) => call.spanId === selectedSpanId))
    );
    if (index >= 0) return index;
    const groupId = spanGroups.get(selectedSpanId)?.groupId;
    return groupId ? rows.findIndex((row) => row.kind === "group" && row.group.groupId === groupId) : -1;
  }, [rows, selectedSpanId, spanGroups]);

  useEffect(() => {
    if (selectedRowIndex >= 0) virtualizer.scrollToIndex(selectedRowIndex, { align: "auto" });
  }, [selectedRowIndex, virtualizer]);

  const items = virtualizer.getVirtualItems();
  const scrollOffset = virtualizer.scrollOffset ?? 0;
  const viewportHeight = virtualizer.scrollRect?.height ?? 0;
  const { visibleStart, visibleEnd } = useMemo(() => {
    let min = Infinity;
    let max = -Infinity;
    for (const item of filterToViewport(items, scrollOffset, viewportHeight)) {
      const row = rows[item.index];
      const times =
        row?.kind === "step" || row?.kind === "user"
          ? spansById.get(row.spanId)
          : row?.kind === "group"
            ? transcriptGroups.get(row.group.groupId)
            : undefined;
      if (!times) continue;
      // Comparisons skip an unparseable time (NaN); Math.min / Math.max would turn the whole range into NaN.
      const start = Date.parse(times.startTime);
      const end = Date.parse(times.endTime);
      if (start < min) min = start;
      if (end > max) max = end;
    }
    return Number.isFinite(min) && Number.isFinite(max)
      ? { visibleStart: min, visibleEnd: max }
      : { visibleStart: undefined, visibleEnd: undefined };
  }, [items, rows, spansById, transcriptGroups, scrollOffset, viewportHeight]);
  useReportVisibleTimeRange({ start: visibleStart, end: visibleEnd, setTimeRange: setScrollTimeRange });

  const handleSelectSpan = useCallback(
    (spanId: string) => {
      const span = spansById.get(spanId);
      if (span && !span.pending) onSpanSelect(span);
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
          {items.map((item) => {
            const row = rows[item.index];
            return (
              <div
                key={item.key}
                data-index={item.index}
                ref={virtualizer.measureElement}
                className={cn("absolute top-0 left-0 w-full", rowGap(row, rows[item.index - 1]))}
              >
                <TrajectoryRowView
                  row={row}
                  spansById={spansById}
                  selectedSpanId={selectedSpanId}
                  traceStartTime={trace?.startTime}
                  transcriptGroup={row.kind === "group" ? transcriptGroups.get(row.group.groupId) : undefined}
                  onToggleHistory={toggleHistory}
                  onToggleGroup={handleToggleGroup}
                  onSelectSpan={handleSelectSpan}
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

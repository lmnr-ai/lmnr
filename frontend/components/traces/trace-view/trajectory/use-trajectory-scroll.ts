import { type Virtualizer } from "@tanstack/react-virtual";
import { useCallback, useEffect, useMemo, useRef } from "react";
import { shallow } from "zustand/shallow";

import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { isRowOfSpan, stepTimeSpanId, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import {
  filterToViewport,
  useReportVisibleTimeRange,
} from "@/components/traces/trace-view/use-report-visible-time-range";

const rowTimes = (row: ViewRow, spansById: Map<string, TraceViewSpan>): [string, string] | undefined => {
  if (row.type === "group") return [row.group.startTime, row.group.endTime];
  const span = spansById.get(stepTimeSpanId(row) ?? "");
  return span ? [span.startTime, span.endTime] : undefined;
};

/**
 * Keeps the list and the rest of the trace view in step: scrolls to the selected span's row (or its collapsed group),
 * to a group picked in the timeline, and reports the time range on screen to the timeline. A span clicked in the list
 * itself (passed to the returned callback) leaves the list where it is: a tool or a subagent selects its caller, whose
 * row may be off screen.
 */
export const useTrajectoryScroll = (
  rows: ViewRow[],
  virtualizer: Virtualizer<HTMLDivElement, Element>,
  spansById: Map<string, TraceViewSpan>,
  ready: boolean
) => {
  const { selectedSpanId, scrollToGroupId, consumeScrollToGroup, setScrollTimeRange } = useTraceViewBaseStore(
    (state) => ({
      selectedSpanId: state.selectedSpan?.spanId,
      scrollToGroupId: state.scrollToGroupId,
      consumeScrollToGroup: state.consumeScrollToGroup,
      setScrollTimeRange: state.setScrollTimeRange,
    }),
    shallow
  );

  const selectedRowIndex = useMemo(() => {
    if (!selectedSpanId) return -1;
    const index = rows.findIndex((row) => isRowOfSpan(row, selectedSpanId));
    return index >= 0 ? index : rows.findIndex((row) => row.type === "group" && row.spanIds.has(selectedSpanId));
  }, [rows, selectedSpanId]);

  // Once per selection: the row's index also changes when a subagent above it folds or unfolds.
  const scrolledToSpanId = useRef<string>(undefined);
  const clickedSpanId = useRef<string>(undefined);
  useEffect(() => {
    if (!ready || selectedRowIndex < 0 || scrolledToSpanId.current === selectedSpanId) return;
    scrolledToSpanId.current = selectedSpanId;
    const isClicked = clickedSpanId.current === selectedSpanId;
    clickedSpanId.current = undefined;
    if (!isClicked) virtualizer.scrollToIndex(selectedRowIndex, { align: "auto" });
  }, [selectedSpanId, selectedRowIndex, virtualizer, ready]);

  useEffect(() => {
    if (!scrollToGroupId || !ready) return;
    const index = rows.findIndex((row) => row.type === "group" && row.group.groupId === scrollToGroupId);
    if (index >= 0) virtualizer.scrollToIndex(index, { align: "start" });
    consumeScrollToGroup();
  }, [scrollToGroupId, rows, virtualizer, ready, consumeScrollToGroup]);

  const items = virtualizer.getVirtualItems();
  const scrollOffset = virtualizer.scrollOffset ?? 0;
  const viewportHeight = virtualizer.scrollRect?.height ?? 0;
  const { start, end } = useMemo(() => {
    let min = Infinity;
    let max = -Infinity;
    for (const item of filterToViewport(items, scrollOffset, viewportHeight)) {
      const times = rows[item.index] && rowTimes(rows[item.index], spansById);
      if (!times) continue;
      min = Math.min(min, new Date(times[0]).getTime());
      max = Math.max(max, new Date(times[1]).getTime());
    }
    return Number.isFinite(min) && Number.isFinite(max)
      ? { start: min, end: max }
      : { start: undefined, end: undefined };
  }, [items, rows, spansById, scrollOffset, viewportHeight]);

  useReportVisibleTimeRange({ start, end, setTimeRange: setScrollTimeRange });

  return useCallback((spanId: string) => {
    clickedSpanId.current = spanId;
  }, []);
};

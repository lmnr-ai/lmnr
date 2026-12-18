import { useVirtualizer } from "@tanstack/react-virtual";
import { memo, useCallback, useMemo, useRef } from "react";
import { shallow } from "zustand/shallow";

import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { buildTrajectoryRows } from "@/components/traces/trace-view/trajectory/build-rows";
import { buildStepRows, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import TrajectoryEmptyState, { TrajectoryPlaceholder } from "@/components/traces/trace-view/trajectory/empty-state";
import TrajectoryListRow from "@/components/traces/trace-view/trajectory/list-row";
import { useOpenMessage } from "@/components/traces/trace-view/trajectory/use-open-message";
import {
  useOnScreenPreviews,
  useTrajectoryPreviews,
} from "@/components/traces/trace-view/trajectory/use-trajectory-previews";
import { useTrajectoryScroll } from "@/components/traces/trace-view/trajectory/use-trajectory-scroll";
import {
  useTrackTrajectoryViewed,
  useTrajectoryView,
} from "@/components/traces/trace-view/trajectory/use-trajectory-view";
import { useStickyGroupRange } from "@/components/traces/trace-view/use-sticky-group-range";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";
import { withPreviews } from "@/lib/traces/trajectory-view";

const ROW_ESTIMATES: Record<ViewRow["type"], number> = { group: 100, step: 180 };
const isChildRow = (row: ViewRow) => row.type === "step" && !!row.groupId;

/** The trace as a conversation: user messages, each LLM call's output, and the tool calls it made. */
const Trajectory = ({
  onSpanSelect,
  isShared = false,
}: {
  onSpanSelect: (span?: TraceViewSpan) => void;
  isShared?: boolean;
}) => {
  const scrollRef = useRef<HTMLDivElement>(null);
  const { trace, spans, isSpansLoading, selectedSpanId, visibleSpanIds, expandedGroups, toggleGroup } =
    useTraceViewBaseStore(
      (state) => ({
        trace: state.trace,
        spans: state.spans,
        isSpansLoading: state.isSpansLoading,
        selectedSpanId: state.selectedSpan?.spanId,
        visibleSpanIds: state.condensedTimelineVisibleSpanIds,
        expandedGroups: state.transcriptExpandedGroups,
        toggleGroup: state.toggleTranscriptGroup,
      }),
      shallow
    );
  const { items, error, isLoading, active } = useTrajectoryView(trace?.id, spans, isSpansLoading, isShared);
  const { previews, request: requestPreviews } = useTrajectoryPreviews(trace?.id, isShared);
  const shownItems = useMemo(() => (items ? withPreviews(items, previews) : items), [items, previews]);

  const spansById = useMemo(() => new Map(spans.map((span) => [span.spanId, span])), [spans]);
  const rows = useMemo(
    () => (shownItems ? buildTrajectoryRows(shownItems, spans, visibleSpanIds, expandedGroups) : []),
    [shownItems, spans, visibleSpanIds, expandedGroups]
  );
  const viewRows = useMemo(() => buildStepRows(rows), [rows]);

  useTrackTrajectoryViewed(trace?.id, items, isShared);

  const isExpandedHeader = useCallback(
    (row: ViewRow) => row.type === "group" && expandedGroups.has(row.group.groupId),
    [expandedGroups]
  );
  const { rangeExtractor, isActiveSticky } = useStickyGroupRange(viewRows, isExpandedHeader, isChildRow);
  const virtualizer = useVirtualizer({
    count: viewRows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (index) => ROW_ESTIMATES[viewRows[index]?.type ?? "step"],
    getItemKey: (index) => viewRows[index]?.key ?? index,
    overscan: 20,
    paddingEnd: 64,
    rangeExtractor,
  });
  useTrajectoryScroll(viewRows, virtualizer, spansById, !isSpansLoading && !!items);

  useOnScreenPreviews(virtualizer, viewRows, spansById, requestPreviews);

  const selectSpanId = useCallback(
    (spanId: string) => {
      const span = spansById.get(spanId);
      if (!span || span.pending) return false;
      onSpanSelect(span);
      return true;
    },
    [spansById, onSpanSelect]
  );
  const openMessage = useOpenMessage(selectSpanId);
  const handleToggleGroup = useCallback(
    (groupId: string) => {
      track("traces", "subagent_group_toggled", { expanded: !expandedGroups.has(groupId), view: "trajectory" });
      toggleGroup(groupId);
    },
    [expandedGroups, toggleGroup]
  );

  const hasLlmCalls = useMemo(() => spans.some((s) => s.spanType === "LLM" || s.spanType === "CACHED"), [spans]);
  if (!trace || isSpansLoading || isLoading) return <TrajectoryPlaceholder />;
  if (spans.length === 0) return <TrajectoryEmptyState message="No spans found." />;
  if (!hasLlmCalls) return <TrajectoryEmptyState message="This trace has no LLM calls." switchTo="tree" />;
  if (!active) return <TrajectoryEmptyState message="No LLM call has finished yet." switchTo="transcript" />;
  if (error || !items) return <TrajectoryEmptyState message="Could not load the trajectory." switchTo="transcript" />;
  if (items.length === 0) {
    return <TrajectoryEmptyState message="The messages of this trace are no longer stored." switchTo="tree" />;
  }
  if (rows.length === 0) return <TrajectoryEmptyState message="No messages match the selected spans." />;

  const virtualItems = virtualizer.getVirtualItems();
  return (
    <div
      ref={scrollRef}
      className="grow h-full w-full styled-scrollbar scrollbar-gutter-stable overflow-x-hidden relative"
      style={{ overflowY: "auto", overflowX: "hidden", contain: "strict", overflowAnchor: "none" }}
    >
      {/* No rows until the scroller is measured (SSR); the placeholder stays inside the ref'd scroller. */}
      {virtualItems.length === 0 ? (
        <div className="flex flex-col gap-2 w-full px-3 py-2">
          <Skeleton className="h-6 w-full" />
          <Skeleton className="h-60 w-full" />
        </div>
      ) : (
        <div style={{ height: virtualizer.getTotalSize(), width: "100%", position: "relative" }}>
          {virtualItems.map((virtualRow) => {
            const row = viewRows[virtualRow.index];
            if (!row) return null;
            return (
              <TrajectoryListRow
                key={virtualRow.key}
                row={row}
                virtualRow={virtualRow}
                sticky={isActiveSticky(virtualRow.index)}
                collapsed={row.type === "group" && !expandedGroups.has(row.group.groupId)}
                selectedSpanId={selectedSpanId}
                measureElement={virtualizer.measureElement}
                onSelectSpanId={selectSpanId}
                onOpenMessage={openMessage}
                onToggleGroup={handleToggleGroup}
              />
            );
          })}
        </div>
      )}
    </div>
  );
};

export default memo(Trajectory);

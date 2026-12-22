import { useVirtualizer } from "@tanstack/react-virtual";
import { type CSSProperties, memo, useCallback, useMemo, useRef, useState } from "react";
import { shallow } from "zustand/shallow";

import { type TraceViewSpan, useTraceViewBaseStore } from "@/components/traces/trace-view/store/base";
import { isChildRow, isRowOfSpan, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import TrajectoryEmptyState, { TrajectoryPlaceholder } from "@/components/traces/trace-view/trajectory/empty-state";
import TrajectoryListRow from "@/components/traces/trace-view/trajectory/list-row";
import { useAgentNames } from "@/components/traces/trace-view/trajectory/use-agent-names";
import { useOpenMessage } from "@/components/traces/trace-view/trajectory/use-open-message";
import {
  useOnScreenPreviews,
  useTrajectoryPreviews,
} from "@/components/traces/trace-view/trajectory/use-trajectory-previews";
import { useTrajectoryRows } from "@/components/traces/trace-view/trajectory/use-trajectory-rows";
import { useTrajectoryScroll } from "@/components/traces/trace-view/trajectory/use-trajectory-scroll";
import {
  useTrackTrajectoryViewed,
  useTrajectoryView,
} from "@/components/traces/trace-view/trajectory/use-trajectory-view";
import { KeptTogglesContext } from "@/components/traces/trace-view/use-kept-toggle";
import { useStickyGroupRange } from "@/components/traces/trace-view/use-sticky-group-range";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";
import { withPreviews } from "@/lib/traces/trajectory-view";

const ROW_ESTIMATES: Record<ViewRow["type"], number> = { group: 80, step: 110 };

// Opaque: a pinned subagent header sits over the rows that scroll under it.
const CARD_COLORS = {
  "--trajectory-card": "color-mix(in oklab, var(--color-foreground) 2%, var(--color-surface))",
  "--trajectory-card-nested": "color-mix(in oklab, var(--color-foreground) 4%, var(--color-surface))",
} as CSSProperties;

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
  const [keptToggles] = useState(() => new Map<string, boolean>());
  const { items, error, isLoading, active } = useTrajectoryView(trace?.id, spans, isSpansLoading, isShared);
  const { previews, request: requestPreviews } = useTrajectoryPreviews(trace?.id, isShared);
  const shownItems = useMemo(() => (items ? withPreviews(items, previews) : items), [items, previews]);

  const spansById = useMemo(() => new Map(spans.map((span) => [span.spanId, span])), [spans]);
  const viewRows = useTrajectoryRows(shownItems, spans, visibleSpanIds, expandedGroups);

  const selectedBlock = useMemo(
    () => (selectedSpanId ? viewRows.find((row) => isRowOfSpan(row, selectedSpanId))?.block?.key : undefined),
    [viewRows, selectedSpanId]
  );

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
    overscan: 8,
    paddingEnd: 64,
    rangeExtractor,
  });
  const markClicked = useTrajectoryScroll(viewRows, virtualizer, spansById, !isSpansLoading && !!items);

  useOnScreenPreviews(virtualizer, viewRows, spansById, requestPreviews);
  const agentNameOf = useAgentNames(trace?.id, viewRows, spansById, isShared);

  const selectSpanId = useCallback(
    (spanId: string) => {
      const span = spansById.get(spanId);
      if (!span || span.pending) return false;
      markClicked(spanId);
      onSpanSelect(span);
      return true;
    },
    [spansById, onSpanSelect, markClicked]
  );
  const openMessage = useOpenMessage(selectSpanId);
  const handleToggleGroup = useCallback(
    (groupId: string) => {
      const isExpanded = expandedGroups.has(groupId);
      track("traces", "subagent_group_toggled", { expanded: !isExpanded, view: "trajectory" });
      // Folded from its pinned header: back to where the header sits, or the list is left past the folded steps.
      const index = viewRows.findIndex((row) => row.type === "group" && row.group.groupId === groupId);
      const start = virtualizer.measurementsCache[index]?.start;
      if (isExpanded && start !== undefined && scrollRef.current && scrollRef.current.scrollTop > start) {
        scrollRef.current.scrollTop = start;
      }
      toggleGroup(groupId);
    },
    [expandedGroups, toggleGroup, viewRows, virtualizer]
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
  if (viewRows.length === 0) return <TrajectoryEmptyState message="No messages match the selected spans." />;

  const virtualItems = virtualizer.getVirtualItems();
  return (
    <KeptTogglesContext.Provider value={keptToggles}>
      <div
        ref={scrollRef}
        className="grow h-full w-full styled-scrollbar scrollbar-gutter-stable overflow-x-hidden relative"
        style={{ overflowY: "auto", overflowX: "hidden", contain: "strict", overflowAnchor: "none", ...CARD_COLORS }}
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
                  agentName={agentNameOf(row)}
                  selectedSpanId={selectedSpanId}
                  blockSelected={!!selectedBlock && row.block?.key === selectedBlock}
                  parentSelected={!!selectedBlock && row.type !== "group" && row.parentBlock?.key === selectedBlock}
                  measureElement={virtualizer.measureElement}
                  onOpenMessage={openMessage}
                  onToggleGroup={handleToggleGroup}
                />
              );
            })}
          </div>
        )}
      </div>
    </KeptTogglesContext.Provider>
  );
};

export default memo(Trajectory);

import { type VirtualItem } from "@tanstack/react-virtual";
import { type CSSProperties } from "react";

import { isRowOfSpan, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import Step from "@/components/traces/trace-view/trajectory/step";
import { ParentCard } from "@/components/traces/trace-view/trajectory/step/block-slice";
import SubagentRow from "@/components/traces/trace-view/trajectory/subagent";
import { type OpenMessage } from "@/components/traces/trace-view/trajectory/use-open-message";

interface TrajectoryListRowProps {
  row: ViewRow;
  virtualRow: VirtualItem;
  /** An expanded subagent's card, pinned while its steps scroll under it. */
  sticky: boolean;
  collapsed: boolean;
  selectedSpanId?: string;
  /** The selected span is in this row's block. */
  blockSelected: boolean;
  measureElement: (element: Element | null) => void;
  onOpenMessage: OpenMessage;
  onToggleGroup: (groupId: string) => void;
}

/** One row of the virtual list: a step or a subagent, placed where the virtualizer measured it. */
export default function TrajectoryListRow({
  row,
  virtualRow,
  sticky,
  collapsed,
  selectedSpanId,
  blockSelected,
  measureElement,
  onOpenMessage,
  onToggleGroup,
}: TrajectoryListRowProps) {
  // `top`, not a transform: a transformed row breaks the sticky "Show less" inside it. Every row is its own stacking
  // context, so no z-index in it gets over a pinned subagent header.
  const position: CSSProperties = sticky
    ? { position: "sticky", top: 0, background: "var(--color-surface)", zIndex: 10 }
    : { position: "absolute", top: virtualRow.start, zIndex: row.type === "group" ? 1 : 0 };

  const isChild = row.type !== "group" && !!row.groupId;

  return (
    <div
      data-index={virtualRow.index}
      ref={measureElement}
      style={{ ...position, left: 0, width: "100%" }}
      // A subagent's steps hang on a guide line under its icon.
      className={isChild ? "pl-4" : undefined}
    >
      {isChild && <ParentCard slice={row.parentBlock} isLast={!!row.isLast} />}
      {row.type === "step" && (
        <Step
          row={row}
          selectedSpanId={selectedSpanId && isRowOfSpan(row, selectedSpanId) ? selectedSpanId : undefined}
          blockSelected={blockSelected}
          onOpenMessage={onOpenMessage}
        />
      )}
      {row.type === "group" && (
        <SubagentRow
          row={row}
          collapsed={collapsed}
          selected={!!selectedSpanId && row.call?.item.spanId === selectedSpanId}
          blockSelected={blockSelected}
          onToggleGroup={onToggleGroup}
        />
      )}
    </div>
  );
}

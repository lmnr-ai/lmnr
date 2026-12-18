import { type VirtualItem } from "@tanstack/react-virtual";
import { type CSSProperties } from "react";

import { stepSpanIds, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import Step from "@/components/traces/trace-view/trajectory/step";
import SubagentHeader from "@/components/traces/trace-view/trajectory/subagent";
import { cn } from "@/lib/utils";

interface TrajectoryListRowProps {
  row: ViewRow;
  virtualRow: VirtualItem;
  /** An expanded subagent's card, pinned while its steps scroll under it. */
  sticky: boolean;
  collapsed: boolean;
  selectedSpanId?: string;
  measureElement: (element: Element | null) => void;
  onSelectSpanId: (spanId: string) => void;
  onOpenMessage: (spanId: string, position?: number) => void;
  onToggleGroup: (groupId: string) => void;
}

/** One row of the virtual list: a step or a subagent card, placed where the virtualizer measured it. */
export default function TrajectoryListRow({
  row,
  virtualRow,
  sticky,
  collapsed,
  selectedSpanId,
  measureElement,
  onSelectSpanId,
  onOpenMessage,
  onToggleGroup,
}: TrajectoryListRowProps) {
  // `top`, not a transform: a transformed row breaks the sticky "Show less" inside it. Every row is its own stacking
  // context, so the icons' z-index stays under a pinned subagent header.
  const position: CSSProperties = sticky
    ? { position: "sticky", top: 0, background: "var(--color-surface)", zIndex: 10 }
    : { position: "absolute", top: virtualRow.start, zIndex: row.type === "group" ? 1 : 0 };

  return (
    <div
      data-index={virtualRow.index}
      ref={measureElement}
      style={{ ...position, left: 0, width: "100%" }}
      className={cn({
        "pt-3": row.type === "group",
        "pb-1": collapsed,
        // A subagent hangs under the step text column: the row's padding, the icon and the gap.
        "pl-10": row.type === "group" || !!row.groupId,
      })}
    >
      {row.type === "step" ? (
        <Step
          row={row}
          selectedSpanId={selectedSpanId && stepSpanIds(row).includes(selectedSpanId) ? selectedSpanId : undefined}
          onSelectSpanId={onSelectSpanId}
          onOpenMessage={onOpenMessage}
        />
      ) : (
        <SubagentHeader row={row} collapsed={collapsed} onToggleGroup={onToggleGroup} />
      )}
    </div>
  );
}

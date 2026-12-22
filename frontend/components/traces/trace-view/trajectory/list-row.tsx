import { type VirtualItem } from "@tanstack/react-virtual";
import { type CSSProperties } from "react";

import { isRowOfSpan, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import Step from "@/components/traces/trace-view/trajectory/step";
import { ParentCard } from "@/components/traces/trace-view/trajectory/step/block-slice";
import SubagentRow from "@/components/traces/trace-view/trajectory/subagent";
import { type OpenMessage } from "@/components/traces/trace-view/trajectory/use-open-message";
import { cn } from "@/lib/utils";

interface TrajectoryListRowProps {
  row: ViewRow;
  virtualRow: VirtualItem;
  /** An expanded subagent's card, pinned while its steps scroll under it. */
  sticky: boolean;
  collapsed: boolean;
  /** A subagent's generated name (`useAgentNames`). */
  agentName: string | null | undefined;
  selectedSpanId?: string;
  /** The selected span is in this row's block. */
  blockSelected: boolean;
  /** In an expanded subagent: the selected span is in the step that started it. */
  parentSelected: boolean;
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
  agentName,
  selectedSpanId,
  blockSelected,
  parentSelected,
  measureElement,
  onOpenMessage,
  onToggleGroup,
}: TrajectoryListRowProps) {
  // `top`, not a transform: a transformed row breaks the sticky "Show less" inside it. Every row is its own stacking
  // context, so the icons' z-index stays under a pinned subagent header.
  const position: CSSProperties = sticky
    ? { position: "sticky", top: 0, background: "var(--color-surface)", zIndex: 10 }
    : { position: "absolute", top: virtualRow.start, zIndex: row.type === "group" ? 1 : 0 };

  const isChild = row.type !== "group" && !!row.groupId;

  return (
    <div
      data-index={virtualRow.index}
      ref={measureElement}
      style={{ ...position, left: 0, width: "100%" }}
      className={cn({
        // A subagent's row continues its step's card (same edges); its steps hang on a guide line under its icon.
        "px-1": row.type === "group",
        "pl-[26px]": isChild,
      })}
    >
      {isChild && <ParentCard slice={row.parentBlock} isLast={!!row.isLast} selected={parentSelected} />}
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
          agentName={agentName}
          selected={!!selectedSpanId && row.call?.item.spanId === selectedSpanId}
          blockSelected={blockSelected}
          onToggleGroup={onToggleGroup}
        />
      )}
    </div>
  );
}

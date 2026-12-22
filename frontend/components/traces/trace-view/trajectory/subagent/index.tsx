import { memo } from "react";

import { type GroupRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { plainText } from "@/components/traces/trace-view/trajectory/plain-text";
import BlockSlice from "@/components/traces/trace-view/trajectory/step/block-slice";
import DisclosureRow from "@/components/traces/trace-view/trajectory/step/disclosure-row";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import SubagentIcon from "@/components/traces/trace-view/trajectory/subagent/icon";
import SubagentTitle from "@/components/traces/trace-view/trajectory/subagent/title";

interface SubagentRowProps {
  row: GroupRow;
  collapsed: boolean;
  agentName: string | null | undefined;
  selected: boolean;
  /** The selected span is in the block this row is part of. */
  blockSelected: boolean;
  onToggleGroup: (groupId: string) => void;
}

/**
 * A subagent in place of the call that spawned it, in that call's card: its title, its totals, and while folded its
 * result. A click unfolds its steps inside the card.
 */
function SubagentRow({ row, collapsed, agentName, selected, blockSelected, onToggleGroup }: SubagentRowProps) {
  const { group } = row;
  // A hand-back tool carries the report of a subagent that ends on a call.
  const output = row.output ?? row.outputCall?.input;
  const toggle = () => onToggleGroup(group.groupId);
  return (
    <>
      {row.block?.starts && <div className="h-4" />}
      <BlockSlice slice={row.block} selected={blockSelected} expanded={!collapsed}>
        {/* The steps' guide line starts at the icon. */}
        {!collapsed && <span className="absolute bottom-0 left-[21px] top-7 w-0.5 bg-subagent/60" />}
        <DisclosureRow
          icon={<SubagentIcon />}
          label="steps"
          open={!collapsed}
          onToggle={toggle}
          selected={selected}
          title={<SubagentTitle row={row} agentName={agentName} />}
          stats={<SpanStats span={group} />}
        >
          {collapsed && output && (
            <p className="line-clamp-2 min-w-0 text-[13px] text-secondary-foreground/95">{plainText(output)}</p>
          )}
        </DisclosureRow>
      </BlockSlice>
    </>
  );
}

export default memo(SubagentRow);

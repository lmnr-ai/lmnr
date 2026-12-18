import { memo, useMemo } from "react";

import { type GroupRow as GroupRowData } from "@/components/traces/trace-view/trajectory/build-steps";
import { AgentGroupHeader } from "@/components/traces/trace-view/transcript/item";

const NO_NAMES = {};

interface GroupRowProps {
  row: GroupRowData;
  collapsed: boolean;
  onToggleGroup: (groupId: string) => void;
}

/** A subagent's card: its first user message and last output, folding its steps. */
function GroupRow({ row, collapsed, onToggleGroup }: GroupRowProps) {
  const { firstLlmSpanId, lastLlmSpanId } = row.group;
  const outputSpanId = lastLlmSpanId ?? firstLlmSpanId;
  const inputPreviews = useMemo(() => (firstLlmSpanId ? { [firstLlmSpanId]: row.input } : {}), [firstLlmSpanId, row]);
  const previews = useMemo(() => (outputSpanId ? { [outputSpanId]: row.output } : {}), [outputSpanId, row]);
  return (
    <AgentGroupHeader
      group={row.group}
      collapsed={collapsed}
      previews={previews}
      inputPreviews={inputPreviews}
      agentNames={NO_NAMES}
      onToggle={() => onToggleGroup(row.group.groupId)}
    />
  );
}

export default memo(GroupRow);

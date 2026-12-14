import { ChevronDown, ChevronRight, SquareArrowOutUpRight } from "lucide-react";
import { memo } from "react";

import { MessageWrapper } from "@/components/traces/span-view/common";
import { renderMessageContent } from "@/components/traces/span-view/messages";
import { type TranscriptListGroup } from "@/components/traces/trace-view/store/types";
import { AgentGroupHeader, GroupChildWrapper } from "@/components/traces/trace-view/transcript/item/agent-group-header";
import { type TrajectoryRow } from "@/lib/traces/trajectory";

const PRESET_KEY = "trajectory";

interface TrajectoryRowViewProps {
  row: TrajectoryRow;
  index: number;
  toolNameMap: Map<string, string>;
  spanName?: string;
  /** The transcript's card for a group row, for its stats. */
  transcriptGroup?: TranscriptListGroup;
  onToggleHistory: () => void;
  onToggleGroup: (groupId: string) => void;
  onOpenSpan: (spanId: string) => void;
}

const SpanLink = ({ name, isOutput, onClick }: { name?: string; isOutput: boolean; onClick: () => void }) => (
  <button
    type="button"
    onClick={onClick}
    className="ml-auto flex min-w-0 items-center gap-1 text-xs text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover/span-message:opacity-100"
  >
    <span className="truncate">
      {name ?? "span"} · {isOutput ? "output" : "input"}
    </span>
    <SquareArrowOutUpRight size={12} className="shrink-0" />
  </button>
);

const NO_AGENT_NAMES = {};

/** A subagent's card, as in the transcript: name, stats and, while collapsed, its first input and last output. */
const GroupCard = ({
  row,
  transcriptGroup,
  onToggle,
}: {
  row: Extract<TrajectoryRow, { kind: "group" }>;
  transcriptGroup?: TranscriptListGroup;
  onToggle: () => void;
}) => {
  if (!transcriptGroup?.firstLlmSpanId) {
    const Icon = row.expanded ? ChevronDown : ChevronRight;
    return (
      <button
        type="button"
        onClick={onToggle}
        className="flex w-full items-center gap-1.5 rounded-lg border px-3 py-2 text-[13px] font-medium hover:overlay-hover"
      >
        <Icon size={14} />
        {row.group.name}
      </button>
    );
  }
  const inputSpanId = transcriptGroup.firstLlmSpanId;
  const outputSpanId = transcriptGroup.lastLlmSpanId ?? inputSpanId;
  return (
    <AgentGroupHeader
      group={transcriptGroup}
      collapsed={!row.expanded}
      inputPreviews={{ [inputSpanId]: row.input }}
      previews={{ [outputSpanId]: row.output }}
      agentNames={NO_AGENT_NAMES}
      onToggle={onToggle}
      className="mx-0"
    />
  );
};

const TrajectoryRowView = ({
  row,
  index,
  toolNameMap,
  spanName,
  transcriptGroup,
  onToggleHistory,
  onToggleGroup,
  onOpenSpan,
}: TrajectoryRowViewProps) => {
  if (row.kind === "history") {
    const Icon = row.expanded ? ChevronDown : ChevronRight;
    return (
      <button
        type="button"
        onClick={onToggleHistory}
        className="flex w-full items-center gap-1.5 rounded-md border border-dashed px-3 py-2 text-sm text-secondary-foreground hover:bg-emphasis-1"
      >
        <Icon size={14} />
        {row.expanded ? "Hide" : "Show"} {row.count} earlier {row.count === 1 ? "message" : "messages"}
      </button>
    );
  }

  if (row.kind === "group") {
    return <GroupCard row={row} transcriptGroup={transcriptGroup} onToggle={() => onToggleGroup(row.group.groupId)} />;
  }

  const link = <SpanLink name={spanName} isOutput={row.isOutput} onClick={() => onOpenSpan(row.spanId)} />;

  const message = (
    <MessageWrapper role={row.role} headerAction={link} stickyRole={false}>
      {renderMessageContent(row.segment, row.localIndex, index, PRESET_KEY, toolNameMap)}
    </MessageWrapper>
  );
  if (!row.group) return message;
  return (
    <GroupChildWrapper isLast={row.groupEnd} className="mx-0 px-2 pt-2">
      <div className={row.groupEnd ? "pb-2" : undefined}>{message}</div>
    </GroupChildWrapper>
  );
};

export default memo(TrajectoryRowView);

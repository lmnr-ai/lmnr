import { ChevronDown, ChevronRight } from "lucide-react";
import { memo, type ReactNode } from "react";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { type TranscriptListGroup } from "@/components/traces/trace-view/store/types";
import ToolCalls from "@/components/traces/trace-view/trajectory/tool-calls";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { AgentGroupHeader, GroupChildWrapper } from "@/components/traces/trace-view/transcript/item/agent-group-header";
import { InputItem } from "@/components/traces/trace-view/transcript/item/input-item";
import { OutputItem } from "@/components/traces/trace-view/transcript/item/output-item";
import SpanItem from "@/components/traces/trace-view/transcript/item/span-item";
import { type TrajectoryRow } from "@/lib/traces/trajectory";

interface TrajectoryRowViewProps {
  row: TrajectoryRow;
  spansById: Map<string, TraceViewSpan>;
  selectedSpanId?: string;
  traceStartTime?: string;
  /** The transcript's card for a group row, for its stats. */
  transcriptGroup?: TranscriptListGroup;
  onToggleHistory: () => void;
  onToggleGroup: (groupId: string) => void;
  onSelectSpan: (spanId: string) => void;
}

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
        className="mx-2 flex w-[calc(100%-1rem)] items-center gap-1.5 rounded-lg border px-3 py-2 text-[13px] font-medium hover:overlay-hover"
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
    />
  );
};

const TrajectoryRowView = ({
  row,
  spansById,
  selectedSpanId,
  traceStartTime,
  transcriptGroup,
  onToggleHistory,
  onToggleGroup,
  onSelectSpan,
}: TrajectoryRowViewProps) => {
  switch (row.kind) {
    case "history": {
      const Icon = row.expanded ? ChevronDown : ChevronRight;
      return (
        <button
          type="button"
          onClick={onToggleHistory}
          className="mx-2 flex w-[calc(100%-1rem)] items-center gap-1.5 rounded-md border border-dashed px-3 py-1.5 text-[13px] text-secondary-foreground hover:bg-emphasis-1"
        >
          <Icon size={14} />
          {row.expanded ? "Hide" : "Show"} {row.count} earlier {row.count === 1 ? "message" : "messages"}
        </button>
      );
    }
    case "history-message":
      return (
        <div className="flex flex-col gap-0.5 px-3 py-1 opacity-80">
          <span className="text-xs font-medium capitalize text-muted-foreground">{row.role}</span>
          <CollapsedTextWithMore text={row.text} lineHeight={17} maxLines={2} />
        </div>
      );
    case "input":
      return <InputItem text={row.text} isLoading={false} startTime={traceStartTime} />;
    case "group":
      return (
        <GroupCard row={row} transcriptGroup={transcriptGroup} onToggle={() => onToggleGroup(row.group.groupId)} />
      );
  }

  let content: ReactNode;
  if (row.kind === "user") {
    content = <InputItem text={row.text} isLoading={false} inGroup={!!row.group} />;
  } else {
    const span = spansById.get(row.spanId);
    const toolCalls = row.toolCalls.length > 0 && (
      <ToolCalls
        calls={row.toolCalls}
        spansById={spansById}
        selectedSpanId={selectedSpanId}
        onSelectSpan={onSelectSpan}
      />
    );
    // Thinking stands in for the output of a step that only called tools, set apart from output text.
    const reasoning = row.reasoning && (
      <div className="pl-7">
        <CollapsedTextWithMore text={row.reasoning} lineHeight={17} maxLines={3} className="italic opacity-70" />
      </div>
    );
    content = span ? (
      <SpanItem
        span={span}
        output={row.text ?? ""}
        onSpanSelect={(s) => onSelectSpan(s.spanId)}
        isSelected={selectedSpanId === row.spanId}
      >
        {reasoning}
        {toolCalls}
      </SpanItem>
    ) : (
      <>
        <OutputItem text={row.text ?? row.reasoning} isLoading={false} />
        {toolCalls}
      </>
    );
  }
  return row.group ? <GroupChildWrapper isLast={row.groupEnd}>{content}</GroupChildWrapper> : content;
};

export default memo(TrajectoryRowView);

import { Bot, ChevronRight } from "lucide-react";
import { memo } from "react";

import { SpanStatsShield } from "@/components/traces/trace-view/span-stats-shield";
import { type GroupRow } from "@/components/traces/trace-view/trajectory/build-steps";
import LabeledText from "@/components/traces/trace-view/trajectory/subagent/labeled-text";
import { cn } from "@/lib/utils";

interface SubagentRowProps {
  row: GroupRow;
  collapsed: boolean;
  selected: boolean;
  onToggleGroup: (groupId: string) => void;
  onSelectSpanId: (spanId: string) => void;
}

/**
 * A subagent, drawn like the tool call that spawned it: its name and totals, and while folded, its input and result.
 * A click selects the call's span (it holds the result) and folds or unfolds the subagent's steps.
 */
function SubagentRow({ row, collapsed, selected, onToggleGroup, onSelectSpanId }: SubagentRowProps) {
  const { group, call } = row;
  // Calls' arguments load with the previews. Without a spawning call, the task the subagent was given; without text
  // at the end, the call it ended with (a hand-back tool carries the report).
  const input = call ? call.item.input : row.input;
  const output = row.output ?? (row.outputCall ? row.outputCall.input : null);
  return (
    <div
      onClick={() => {
        if (call?.item.spanId) onSelectSpanId(call.item.spanId);
        onToggleGroup(group.groupId);
      }}
      className={cn(
        "mr-1 flex cursor-pointer flex-col gap-1 rounded-md bg-emphasis-1 px-1.5 py-1.5 transition-colors hover:bg-emphasis-2",
        selected && "bg-primary/10 hover:bg-primary/15"
      )}
    >
      <div className="flex min-w-0 items-center gap-2">
        <Bot size={13} className="shrink-0 text-subagent" />
        <span className="min-w-0 truncate text-[13px]">{group.name}</span>
        <div className="ml-auto flex shrink-0 items-center gap-1 text-muted-foreground">
          <SpanStatsShield
            variant="inline"
            startTime={group.startTime}
            endTime={group.endTime}
            inputTokens={group.inputTokens}
            outputTokens={group.outputTokens}
            cost={group.totalCost}
            cacheReadInputTokens={group.cacheReadInputTokens}
          />
          <ChevronRight size={13} className={cn("transition-transform", !collapsed && "rotate-90")} />
        </div>
      </div>
      {collapsed && (
        <>
          <LabeledText label="In" text={input} />
          <LabeledText label="Out" text={output} />
        </>
      )}
    </div>
  );
}

export default memo(SubagentRow);

import { Bot, ChevronRight } from "lucide-react";
import { memo } from "react";

import { SpanStatsShield } from "@/components/traces/trace-view/span-stats-shield";
import { type GroupRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { cn } from "@/lib/utils";

interface SubagentHeaderProps {
  row: GroupRow;
  collapsed: boolean;
  onToggleGroup: (groupId: string) => void;
}

const Labeled = ({ label, text }: { label: string; text: string }) => (
  <div className="flex min-w-0 gap-2">
    <span className="w-7 shrink-0 pt-px text-xs text-muted-foreground">{label}</span>
    <CollapsedTextWithMore text={text} lineHeight={17} maxLines={2} className="min-w-0 flex-1" />
  </div>
);

/** A subagent's panel header: its name and totals, and while folded, the task it got and its last output. */
function SubagentHeader({ row, collapsed, onToggleGroup }: SubagentHeaderProps) {
  const { group } = row;
  return (
    <div
      onClick={() => onToggleGroup(group.groupId)}
      className={cn(
        "mr-2.5 flex cursor-pointer flex-col gap-1.5 bg-emphasis-1 px-2.5 py-2 transition-colors hover:bg-emphasis-2",
        collapsed ? "rounded-xl" : "rounded-t-xl"
      )}
    >
      <div className="flex h-5 min-w-0 items-center gap-2.5">
        <span className="flex size-5 shrink-0 items-center justify-center rounded bg-subagent-icon-background">
          <Bot size={12} className="text-white" />
        </span>
        <span className="truncate text-[13px] font-medium text-foreground">{group.name}</span>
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
      {collapsed && (row.input || row.output) && (
        <div className="flex flex-col gap-1 pl-[30px]">
          {row.input && <Labeled label="In" text={row.input} />}
          {row.output && <Labeled label="Out" text={row.output} />}
        </div>
      )}
    </div>
  );
}

export default memo(SubagentHeader);

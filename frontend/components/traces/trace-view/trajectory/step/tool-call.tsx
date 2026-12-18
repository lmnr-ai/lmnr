import { CircleAlert } from "lucide-react";

import { createSpanTypeIcon } from "@/components/traces/span-type-icon";
import { type ToolRow } from "@/components/traces/trace-view/trajectory/build-steps";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import { getSpanDisplayName } from "@/components/traces/trace-view/utils";
import { Skeleton } from "@/components/ui/skeleton";
import { SpanType } from "@/lib/traces/types";
import { SPAN_ERROR_COLOR, SPAN_TYPE_TO_COLOR } from "@/lib/traces/utils";
import { cn } from "@/lib/utils";

interface ToolCallProps {
  tool: ToolRow;
  selected: boolean;
  onSelect: () => void;
}

/** A tool call on one line: its name and arguments. Its result is in the TOOL span. */
export default function ToolCall({ tool, selected, onSelect }: ToolCallProps) {
  const { item, span } = tool;
  const error = span?.status === "error";
  return (
    <div
      onClick={onSelect}
      className={cn(
        "flex min-w-0 cursor-pointer items-center gap-2 rounded-md px-1.5 py-1 transition-colors hover:bg-emphasis-1",
        selected && "bg-primary/10 hover:bg-primary/15"
      )}
    >
      <span className="flex shrink-0" style={{ color: error ? SPAN_ERROR_COLOR : SPAN_TYPE_TO_COLOR[SpanType.TOOL] }}>
        {error ? <CircleAlert size={13} /> : createSpanTypeIcon(SpanType.TOOL, undefined, 13)}
      </span>
      <span className="shrink-0 whitespace-nowrap text-[13px]">{span ? getSpanDisplayName(span) : item.name}</span>
      {item.input === undefined ? (
        <Skeleton className="h-3 w-40 max-w-[40%]" />
      ) : (
        item.input && <span className="min-w-0 truncate text-[13px] text-muted-foreground">{item.input}</span>
      )}
      <div className="ml-auto shrink-0 text-muted-foreground">
        <SpanStats span={span} />
      </div>
    </div>
  );
}

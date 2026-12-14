import { memo } from "react";

import SpanTypeIcon from "@/components/traces/span-type-icon";
import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { durationMsBetween, formatDurationMs } from "@/lib/traces/format";
import { type TrajectoryToolCall } from "@/lib/traces/trajectory";
import { SpanType } from "@/lib/traces/types";
import { cn } from "@/lib/utils";

interface ToolCallsProps {
  calls: TrajectoryToolCall[];
  spansById: Map<string, TraceViewSpan>;
  selectedSpanId?: string;
  onSelectSpan: (spanId: string) => void;
}

/** A step's tool calls, one line each: name and arguments, plus the matched TOOL span's status and duration. */
const ToolCalls = ({ calls, spansById, selectedSpanId, onSelectSpan }: ToolCallsProps) => (
  <div className="flex flex-col gap-0.5 pl-6">
    {calls.map((call, i) => {
      const span = call.spanId ? spansById.get(call.spanId) : undefined;
      return (
        <button
          key={i}
          type="button"
          disabled={!span}
          onClick={(e) => {
            e.stopPropagation();
            if (span) onSelectSpan(span.spanId);
          }}
          className={cn(
            "flex min-w-0 items-center gap-1.5 rounded px-1 py-0.5 text-left text-xs",
            span && "cursor-pointer hover:bg-emphasis-2",
            span && span.spanId === selectedSpanId && "bg-primary/15"
          )}
        >
          <SpanTypeIcon
            spanType={SpanType.TOOL}
            status={span?.status}
            containerWidth={16}
            containerHeight={16}
            size={11}
            className="shrink-0"
          />
          <span className="shrink-0 font-medium text-secondary-foreground">{call.name}</span>
          <span className="min-w-0 truncate font-mono text-muted-foreground">{call.args}</span>
          {span && !span.pending && (
            <span className="ml-auto shrink-0 pl-2 text-muted-foreground">
              {formatDurationMs(durationMsBetween(span.startTime, span.endTime))}
            </span>
          )}
        </button>
      );
    })}
  </div>
);

export default memo(ToolCalls);

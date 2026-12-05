import SpanTypeIcon from "@/components/traces/span-type-icon";
import { Skeleton } from "@/components/ui/skeleton";
import { SpanType, type TraceRow } from "@/lib/traces/types";
import { isStringDateOld } from "@/lib/traces/utils";
import { cn } from "@/lib/utils";

const EMPTY_SPAN_ID = "00000000-0000-0000-0000-000000000000";

/** Root span type + name. A trace whose root span hasn't landed yet pulses until it is old enough to give up on. */
export default function RootSpanCell({ trace }: { trace: TraceRow }) {
  const { topSpanId, topSpanName, topSpanType, endTime } = trace;
  const hasTopSpan = !!topSpanId && topSpanId !== EMPTY_SPAN_ID;
  const shouldAnimate = !hasTopSpan && !isStringDateOld(endTime);

  return (
    <div className="flex cursor-pointer items-center gap-2">
      <SpanTypeIcon
        className={cn("z-10 flex-none", shouldAnimate && "animate-pulse")}
        spanType={hasTopSpan ? (topSpanType ?? SpanType.DEFAULT) : SpanType.DEFAULT}
      />
      {topSpanName ? (
        <div
          title={topSpanName}
          className={cn(
            "truncate",
            hasTopSpan ? "text-foreground-100" : "text-muted-foreground",
            shouldAnimate && "animate-pulse"
          )}
        >
          {topSpanName}
        </div>
      ) : (
        <Skeleton className="h-4 w-14 rounded-full" />
      )}
    </div>
  );
}

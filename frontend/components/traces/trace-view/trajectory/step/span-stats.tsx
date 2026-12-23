import { SpanStatsShield } from "@/components/traces/trace-view/span-stats-shield";
import { type TraceViewListSpan } from "@/components/traces/trace-view/store/base";

type Stats = Pick<
  TraceViewListSpan,
  "startTime" | "endTime" | "inputTokens" | "outputTokens" | "totalCost" | "cacheReadInputTokens"
>;

export default function SpanStats({ span }: { span?: Stats }) {
  if (!span) return null;
  return (
    <SpanStatsShield
      variant="inline"
      startTime={span.startTime}
      endTime={span.endTime}
      inputTokens={span.inputTokens}
      outputTokens={span.outputTokens}
      cost={span.totalCost}
      cacheReadInputTokens={span.cacheReadInputTokens}
    />
  );
}

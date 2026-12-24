import assert from "node:assert/strict";
import { it } from "node:test";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { aggregateSpanMetrics } from "@/lib/actions/spans/utils";
import { SpanType } from "@/lib/traces/types";

it("aggregates deep traces without exhausting the call stack", () => {
  const spans = Array.from({ length: 20_001 }, (_, i) => ({
    spanId: String(i),
    parentSpanId: i ? String(i - 1) : undefined,
    spanType: i === 20_000 ? SpanType.LLM : SpanType.DEFAULT,
    inputTokens: 7,
  })) as TraceViewSpan[];

  const result = aggregateSpanMetrics(spans);
  assert.equal(result.length, spans.length);
  assert.equal(result[0].aggregatedMetrics?.inputTokens, 7);
});

it("sums siblings in an unordered trace and leaves non-LLM leaves alone", () => {
  const spans = [
    { spanId: "a", parentSpanId: "root", spanType: SpanType.LLM, inputTokens: 2 },
    { spanId: "root", spanType: SpanType.DEFAULT },
    { spanId: "b", parentSpanId: "root", spanType: SpanType.LLM, inputTokens: 3 },
    { spanId: "tool", parentSpanId: "root", spanType: SpanType.TOOL },
  ] as TraceViewSpan[];

  const result = aggregateSpanMetrics(spans);
  assert.equal(result[1].aggregatedMetrics?.inputTokens, 5);
  assert.equal(result[3], spans[3]);
});

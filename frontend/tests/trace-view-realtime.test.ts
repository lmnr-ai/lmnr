import assert from "node:assert/strict";
import { it } from "node:test";

import { type TraceViewSpan, type TraceViewTrace } from "@/components/traces/trace-view/store/base";
import { onRealtimeUpdateSpans } from "@/components/traces/trace-view/utils";
import { type RealtimeSpan, SpanType } from "@/lib/traces/types";

const span = (spanId: string, overrides: Partial<RealtimeSpan> = {}): RealtimeSpan => ({
  spanId,
  traceId: "trace",
  projectId: "project",
  name: spanId,
  startTime: new Date(10).toISOString(),
  endTime: new Date(20).toISOString(),
  createdAt: new Date(30).toISOString(),
  spanType: SpanType.DEFAULT,
  attributes: {},
  ...overrides,
});

it("applies a span_update in one trace write and one span write", () => {
  let trace: TraceViewTrace | undefined = {
    id: "trace",
    startTime: new Date(10).toISOString(),
    endTime: new Date(20).toISOString(),
    totalTokens: 1,
    inputTokens: 1,
    outputTokens: 0,
    inputCost: 0,
    outputCost: 0,
    totalCost: 0,
    metadata: "",
    status: "success",
    traceType: "DEFAULT",
    visibility: "private",
    hasBrowserSession: false,
  };
  let spans: TraceViewSpan[] = [];
  let spanWrites = 0;
  let traceWrites = 0;
  let browserWrites = 0;
  const update = onRealtimeUpdateSpans(
    (next) => {
      spanWrites++;
      spans = typeof next === "function" ? next(spans) : next;
    },
    (next) => {
      traceWrites++;
      trace = typeof next === "function" ? next(trace) : next;
    },
    (show) => {
      assert.equal(show, true);
      browserWrites++;
    }
  );

  update([]);
  update([
    span("child", {
      spanType: SpanType.LLM,
      parentSpanId: "root",
      attributes: {
        "lmnr.span.ids_path": ["root", "child"],
        "lmnr.span.path": ["root", "child"],
        "gen_ai.usage.input_tokens": 5,
        "gen_ai.usage.cache_creation_input_tokens": 2,
        "gen_ai.usage.input_cost": 0.25,
      },
    }),
    span("cached", {
      spanType: SpanType.CACHED,
      endTime: new Date(40).toISOString(),
      attributes: { "gen_ai.usage.output_tokens": 3, "lmnr.internal.has_browser_session": true },
    }),
    span("root", {
      startTime: new Date(0).toISOString(),
      attributes: { "gen_ai.usage.input_tokens": 100, "lmnr.internal.has_browser_session": true },
    }),
  ]);

  assert.deepEqual([spanWrites, traceWrites, browserWrites], [1, 1, 1]);
  assert.equal(trace.startTime, new Date(0).toISOString());
  assert.equal(trace.endTime, new Date(40).toISOString());
  assert.equal(trace.totalTokens, 9);
  assert.equal(trace.cacheCreationInputTokens, 2);
  assert.equal(trace.totalCost, 0.25);
  assert.deepEqual(
    spans.map((s) => s.spanId),
    ["root", "child", "cached"]
  );
  assert.equal(spans[0].aggregatedMetrics?.inputTokens, 5);

  spans[0].collapsed = true;
  update([span("root"), span("root", { name: "last" })]);
  assert.equal(spans.length, 3);
  assert.equal(spans[0].name, "last");
  assert.equal(spans[0].collapsed, true);

  update([span("tool", { parentSpanId: "child", spanType: SpanType.TOOL })]);
  assert.equal(spans[0].aggregatedMetrics, undefined);
  assert.equal(spans[1].aggregatedMetrics, undefined);
  assert.equal(spans[1].inputTokens, 5);
});

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { type TrajectoryLlmSpan, type TrajectoryToolSpan } from "@/lib/traces/trajectory";

const isLlm = (span: TraceViewSpan) => span.spanType === "LLM" || span.spanType === "CACHED";

const startTimeOf = (span: TraceViewSpan) => {
  const time = Date.parse(span.startTime);
  return Number.isFinite(time) ? time : 0;
};

/** The calls that started subagents, by the TOOL span that ran each: Claude Code writes them on the subagent's spans. */
const spawningCallIds = (spans: TraceViewSpan[]) =>
  new Map(
    spans.flatMap(({ attributes }) => {
      const spanId: string | undefined = attributes?.["lmnr.spawning_subagent.span_id"];
      const callId: string | undefined = attributes?.["lmnr.spawning_subagent.tool_use_id"];
      return spanId && callId ? [[spanId, callId] as const] : [];
    })
  );

/**
 * LLM spans inside or around another one: a framework's span and the provider call it wraps have the same output. One
 * below a tool is a subagent's, not a wrapped call.
 */
const nestedLlmIds = (spans: TraceViewSpan[]) => {
  const byId = new Map(spans.map((span) => [span.spanId, span]));
  const nested = new Set<string>();
  for (const span of spans) {
    if (!isLlm(span)) continue;
    let parent = byId.get(span.parentSpanId ?? "");
    while (parent && !isLlm(parent) && parent.spanType !== "TOOL") parent = byId.get(parent.parentSpanId ?? "");
    if (parent && isLlm(parent)) nested.add(span.spanId).add(parent.spanId);
  }
  return nested;
};

/** The finished LLM and TOOL spans a trajectory request sends, with what the server needs to connect them. */
export const buildTrajectoryRequest = (spans: TraceViewSpan[]) => {
  const spawning = spawningCallIds(spans);
  const nested = nestedLlmIds(spans);
  const llmSpans: TrajectoryLlmSpan[] = [];
  const toolSpans: TrajectoryToolSpan[] = [];
  for (const span of spans) {
    if (span.pending) continue;
    const base = { spanId: span.spanId, name: span.name, startTime: startTimeOf(span) };
    if (isLlm(span)) llmSpans.push(nested.has(span.spanId) ? { ...base, nested: true } : base);
    else if (span.spanType === "TOOL") {
      const callId: string | undefined =
        span.attributes?.["gen_ai.tool.call.id"] ??
        span.attributes?.["ai.toolCall.id"] ??
        span.attributes?.["claude_code.tool.id"] ??
        spawning.get(span.spanId) ??
        undefined;
      toolSpans.push({ ...base, callId });
    }
  }
  return { llmSpans, toolSpans };
};

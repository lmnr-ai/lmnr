import { capitalize, get } from "lodash";

import { createSpanTypeIcon } from "@/components/traces/span-type-icon";
import { type TraceViewListSpan, type TraceViewSpan, type TraceViewTrace } from "@/components/traces/trace-view/store";
import { type ColumnFilter } from "@/components/ui/infinite-datatable/ui/datatable-filter/utils";
import { aggregateSpanMetrics } from "@/lib/actions/spans/utils.ts";
import { type RealtimeSpan, SpanType } from "@/lib/traces/types";

export const enrichSpansWithPending = (existingSpans: TraceViewSpan[]): TraceViewSpan[] => {
  const existingSpanIds = new Set(existingSpans.map((span) => span.spanId));
  const pendingSpans = new Map<string, TraceViewSpan>();

  // First, add all existing pending spans to the pendingSpans map
  for (const span of existingSpans) {
    if (span.pending) {
      pendingSpans.set(span.spanId, span);
    }
  }

  for (const span of existingSpans) {
    if (span.parentSpanId) {
      const parentSpanIds = span.attributes["lmnr.span.ids_path"] as string[] | undefined;
      const parentSpanNames = span.attributes["lmnr.span.path"] as string[] | undefined;

      if (
        parentSpanIds === undefined ||
        parentSpanNames === undefined ||
        parentSpanIds.length === 0 ||
        parentSpanNames.length === 0 ||
        parentSpanIds.length !== parentSpanNames.length
      ) {
        continue;
      }

      const startTime = new Date(span.startTime);
      const endTime = new Date(span.endTime);
      for (let i = 0; i < parentSpanIds.length; i++) {
        const spanId = parentSpanIds[i];
        const spanName = parentSpanNames[i];

        // Skip if this span exists and is not pending
        if (existingSpanIds.has(spanId) && !pendingSpans.has(spanId)) {
          continue;
        }

        if (pendingSpans.has(spanId)) {
          // Update the time range of the pending span to cover all its children
          const existingStartTime = new Date(pendingSpans.get(spanId)!.startTime);
          const existingEndTime = new Date(pendingSpans.get(spanId)!.endTime);
          pendingSpans.set(spanId, {
            ...pendingSpans.get(spanId)!,
            startTime: (startTime < existingStartTime ? startTime : existingStartTime).toISOString(),
            endTime: (endTime > existingEndTime ? endTime : existingEndTime).toISOString(),
          });
          continue;
        }

        const parentSpanId = i > 0 ? parentSpanIds[i - 1] : undefined;
        const pendingSpan: TraceViewSpan = {
          spanId,
          name: spanName,
          parentSpanId,
          startTime: new Date(span.startTime).toISOString(),
          endTime: new Date(span.endTime).toISOString(),
          attributes: {},
          inputCost: 0,
          outputCost: 0,
          totalCost: 0,
          inputTokens: 0,
          outputTokens: 0,
          totalTokens: 0,
          cacheReadInputTokens: 0,
          reasoningTokens: 0,
          traceId: span.traceId,
          spanType: SpanType.DEFAULT,
          pending: true,
          status: span.status,
          collapsed: false,
        };
        pendingSpans.set(spanId, pendingSpan);
      }
    }
  }

  // Filter out existing spans that are pending (to avoid duplicates)
  const nonPendingExistingSpans = existingSpans.filter((span) => !span.pending);

  return [...nonPendingExistingSpans, ...pendingSpans.values()];
};

export const filterColumns: ColumnFilter[] = [
  {
    key: "span_id",
    name: "ID",
    dataType: "string",
  },
  {
    name: "Type",
    dataType: "enum",
    key: "span_type",
    options: Object.values(SpanType).map((v) => ({
      label: v,
      value: v,
      icon: createSpanTypeIcon(v, "w-4 h-4", 14),
    })),
  },
  {
    name: "Status",
    dataType: "enum",
    key: "status",
    options: ["success", "error"].map((v) => ({
      label: capitalize(v),
      value: v,
    })),
  },
  {
    key: "name",
    name: "Name",
    dataType: "string",
  },
  {
    key: "duration",
    name: "Duration",
    dataType: "number",
  },
  {
    key: "total_tokens",
    name: "Tokens",
    dataType: "number",
  },
  {
    key: "total_cost",
    name: "Cost",
    dataType: "number",
  },
  {
    key: "tags",
    name: "Tags",
    dataType: "array",
  },
  {
    key: "model",
    name: "Model",
    dataType: "string",
  },
];

const realtimeUpdate = (newSpan: RealtimeSpan) => {
  const inputTokens = get(newSpan.attributes, "gen_ai.usage.input_tokens", 0);
  const outputTokens = get(newSpan.attributes, "gen_ai.usage.output_tokens", 0);
  const cacheReadInputTokens = get(newSpan.attributes, "gen_ai.usage.cache_read_input_tokens", 0);
  const cacheCreationInputTokens = get(newSpan.attributes, "gen_ai.usage.cache_creation_input_tokens", 0);
  const reasoningTokens = get(newSpan.attributes, "gen_ai.usage.reasoning_tokens", 0);
  const totalTokens = inputTokens + outputTokens;
  const inputCost = get(newSpan.attributes, "gen_ai.usage.input_cost", 0);
  const outputCost = get(newSpan.attributes, "gen_ai.usage.output_cost", 0);
  const totalCost = get(newSpan.attributes, "gen_ai.usage.cost", inputCost + outputCost);
  const model = get(newSpan.attributes, "gen_ai.response.model") ?? get(newSpan.attributes, "gen_ai.request.model");

  return {
    cacheCreationInputTokens,
    span: {
      ...newSpan,
      totalTokens,
      inputTokens,
      outputTokens,
      cacheReadInputTokens,
      reasoningTokens,
      inputCost,
      outputCost,
      totalCost,
      model,
      collapsed: false,
    },
  };
};

export const onRealtimeUpdateSpans =
  (
    setSpans: (spans: TraceViewSpan[] | ((prevSpans: TraceViewSpan[]) => TraceViewSpan[])) => void,
    setTrace: (trace?: TraceViewTrace | ((prevTrace?: TraceViewTrace) => TraceViewTrace | undefined)) => void,
    setShowBrowserSession: (show: boolean) => void
  ) =>
  (batch: RealtimeSpan[]) => {
    if (batch.length === 0) return;
    if (batch.some((span) => span.attributes["lmnr.internal.has_browser_session"])) {
      setShowBrowserSession(true);
    }

    const updates = batch.map(realtimeUpdate);
    setTrace((trace) => {
      if (!trace) return trace;

      const next = { ...trace };
      for (const { span, cacheCreationInputTokens } of updates) {
        if (Date.parse(span.startTime) <= Date.parse(next.startTime)) next.startTime = span.startTime;
        if (Date.parse(span.endTime) >= Date.parse(next.endTime)) next.endTime = span.endTime;

        // Only LLM and cached LLM spans contribute to persisted trace totals (LAM-1873).
        if (span.spanType !== SpanType.LLM && span.spanType !== SpanType.CACHED) continue;
        next.totalTokens += span.totalTokens;
        next.inputTokens += span.inputTokens;
        next.outputTokens += span.outputTokens;
        next.cacheReadInputTokens = (next.cacheReadInputTokens || 0) + span.cacheReadInputTokens;
        next.cacheCreationInputTokens = (next.cacheCreationInputTokens || 0) + cacheCreationInputTokens;
        next.reasoningTokens = (next.reasoningTokens || 0) + span.reasoningTokens;
        next.inputCost += span.inputCost;
        next.outputCost += span.outputCost;
        next.totalCost += span.totalCost;
      }
      return next;
    });

    setSpans((spans) => {
      // Keep the last update per ID, including replacements for pending parents.
      const incoming = new Map(updates.map(({ span }) => [span.spanId, span]));
      const newSpans = spans.map((span) => {
        const replacement = incoming.get(span.spanId);
        if (replacement) {
          incoming.delete(span.spanId);
          return { ...replacement, collapsed: span.collapsed };
        }
        // A former LLM leaf can gain children. Rebuild from raw spans so a
        // previous aggregate cannot survive when the new subtree has none.
        if (!span.aggregatedMetrics) return span;
        const { aggregatedMetrics: _, ...raw } = span;
        return raw;
      });
      for (const span of incoming.values()) newSpans.push(span);

      newSpans.sort((a, b) => Date.parse(a.startTime) - Date.parse(b.startTime));
      return aggregateSpanMetrics(enrichSpansWithPending(newSpans));
    });
  };

export const findSpanToSelect = (
  spans: TraceViewSpan[],
  spanId: string | undefined,
  searchParams: URLSearchParams
): TraceViewSpan | undefined => {
  const urlSpanId = spanId || searchParams.get("spanId");
  if (urlSpanId) {
    const spanFromUrl = spans.find((span) => span.spanId === urlSpanId);
    if (spanFromUrl) return spanFromUrl;
  }

  return spans?.[0];
};

export const getSpanDisplayName = (span: TraceViewSpan | TraceViewListSpan) => {
  const modelName = span.model;
  return (span.spanType === "LLM" || span.spanType === "CACHED") && modelName ? modelName : span.name;
};

export const getLLMMetrics = (span: TraceViewSpan) => {
  if (span.aggregatedMetrics?.hasLLMDescendants) {
    return {
      inputTokens: span.aggregatedMetrics.inputTokens,
      outputTokens: span.aggregatedMetrics.outputTokens,
      cost: span.aggregatedMetrics.totalCost,
      cacheReadInputTokens: span.aggregatedMetrics.cacheReadInputTokens,
      reasoningTokens: span.aggregatedMetrics.reasoningTokens,
    };
  }

  if (span.spanType !== "LLM") return null;

  const inputTokensValue = span.inputTokens ?? 0;
  const outputTokensValue = span.outputTokens ?? 0;
  const costValue = span.totalCost || (span.inputCost ?? 0) + (span.outputCost ?? 0);
  const cacheTokensValue = span.cacheReadInputTokens ?? 0;
  const reasoningTokensValue = span.reasoningTokens ?? 0;

  if (costValue === 0 && inputTokensValue === 0 && outputTokensValue === 0) return null;

  return {
    inputTokens: inputTokensValue,
    outputTokens: outputTokensValue,
    cost: costValue,
    cacheReadInputTokens: cacheTokensValue,
    reasoningTokens: reasoningTokensValue,
  };
};

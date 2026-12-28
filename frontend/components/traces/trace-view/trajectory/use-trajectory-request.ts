import { useMemo } from "react";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { buildTrajectoryRequest } from "@/lib/traces/trajectory-request";

/**
 * FNV-1a over the span ids the request sends. A trace view search swaps the spans for a subset that can be the same
 * size, so counts alone would reuse links made for other spans. A finished span's start time and call id do not change,
 * so its id stands for them.
 */
const spanSetKey = (spans: { spanId: string }[]) => {
  let hash = 0x811c9dc5;
  for (const { spanId } of spans) {
    for (let i = 0; i < spanId.length; i++) hash = Math.imul(hash ^ spanId.charCodeAt(i), 0x01000193) >>> 0;
    hash = Math.imul(hash ^ 0x2c, 0x01000193) >>> 0;
  }
  return hash;
};

/**
 * What a trajectory request sends: the trace's finished LLM and TOOL spans, and a key that changes when they do (a live
 * trace finishes another one, or a search narrows them).
 */
export const useTrajectoryRequest = (spans: TraceViewSpan[]) => {
  const body = useMemo(() => buildTrajectoryRequest(spans), [spans]);
  const spanSet = useMemo(() => `${spanSetKey(body.llmSpans)}:${spanSetKey(body.toolSpans)}`, [body]);
  return { body, spanSet };
};

import { isPlainObject, sortBy } from "lodash";

import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { processMessages } from "@/lib/spans/process-messages";
import { normalizeSpanPayload } from "@/lib/spans/turn";
import { normalizeMessage, preview, type TurnPart } from "@/lib/spans/turn-parts";

/** A message an LLM call produced, as `trajectory_messages` returns it. */
export interface TrajectoryOutputRow {
  spanId: string;
  /** Index in the span's output. */
  position: number;
  /** Raw JSON; `null` when the content is no longer stored. */
  message: string;
}

export interface TrajectoryLlmSpan {
  spanId: string;
  name: string;
  startTime: number;
}

/** A TOOL span of the trace, for linking the calls an LLM made to the spans that ran them. */
export interface TrajectoryToolSpan {
  spanId: string;
  name: string;
  callId?: string;
  startTime: number;
}

export interface TrajectoryToolCall {
  id?: string;
  name: string;
  args: unknown;
  /** The TOOL span that ran the call, when one matches. */
  spanId?: string;
}

/** One LLM call's output. */
export interface TrajectoryStep {
  spanId: string;
  /** The output messages as a JSON array: the payload the span's `output_preview` holds. */
  output: string;
  text: string | null;
  /** The model's thinking, kept only when the output has no text. */
  reasoning: string | null;
  toolCalls: TrajectoryToolCall[];
}

/** What an LLM row shows under its output: its thinking, and the calls no TOOL span ran. */
export interface TrajectoryStepDetails {
  reasoning: string | null;
  toolCalls: { name: string; args: string }[];
}

/** What the transcript reads from the trajectory instead of the spans. */
export interface TranscriptTrajectory {
  /**
   * Row previews by span id: each LLM span with an output in the trajectory ("" when it only called tools), and each
   * TOOL span that ran one of its calls (the call's arguments).
   */
  previews: Record<string, string>;
  details: Record<string, TrajectoryStepDetails>;
}

export const TEXT_LENGTH = 2000;

export const clip = (text: string, length: number) => (text.length > length ? `${text.slice(0, length)}…` : text);

export const joinText = (parts: TurnPart[], kind: "text" | "reasoning"): string | null => {
  const text = parts.flatMap((p) => (p.kind === kind && p.text.trim() ? [p.text.trim()] : [])).join("\n\n");
  return text || null;
};

export const tryParse = (json: string): unknown => {
  try {
    return JSON.parse(json);
  } catch {
    return json;
  }
};

/** A lone argument reads as its value, flat arguments as `key: value` pairs; anything nested gets the heuristic. */
export const argsPreview = (args: unknown): string => {
  if (isPlainObject(args)) {
    const entries = Object.entries(args as Record<string, unknown>);
    if (entries.length === 1 && typeof entries[0][1] === "string") return preview(entries[0][1]);
    if (entries.length > 0 && entries.every(([, v]) => v === null || typeof v !== "object")) {
      return preview(entries.map(([k, v]) => `${k}: ${v}`).join(", "));
    }
  }
  return tryHeuristicPreview(args) ?? preview(args);
};

// The OpenAI Agents SDK stores a Responses output as the whole response, which the parsers recognize only on its own:
// in an array its items read as a bare parts list.
const isResponseObject = (value: unknown) =>
  isPlainObject(value) && (value as { object?: unknown }).object === "response";

/**
 * One step per LLM span with a stored output. A span's messages are parsed together: detection needs the whole payload
 * (an OpenAI choice only parses as part of an output). A span whose output is not in the trajectory has no step.
 */
export const parseTrajectorySteps = (rows: TrajectoryOutputRow[]): TrajectoryStep[] => {
  const bySpan = new Map<string, TrajectoryOutputRow[]>();
  for (const row of rows) {
    if (row.message === "null") continue;
    bySpan.set(row.spanId, [...(bySpan.get(row.spanId) ?? []), row]);
  }

  return [...bySpan].map(([spanId, spanRows]) => {
    const ordered = sortBy(spanRows, (r) => r.position);
    const payloads = ordered.map((r) => normalizeSpanPayload(tryParse(r.message)));
    const response = payloads.length === 1 && isResponseObject(payloads[0]);
    const segment = processMessages(response ? payloads[0] : payloads);
    const messages = segment.messages.map((raw, index) => ({ raw, parts: normalizeMessage(segment, index)?.parts }));
    const parts = messages.flatMap((m) => m.parts ?? []);
    const unparsed = messages.flatMap((m) => (m.parts ? [] : [tryHeuristicPreview(m.raw)]));
    const text = [joinText(parts, "text"), ...unparsed].filter(Boolean).join("\n\n") || null;
    const reasoning = text ? null : joinText(parts, "reasoning");
    return {
      spanId,
      output: response ? ordered[0].message : `[${ordered.map((r) => r.message).join(",")}]`,
      text,
      reasoning: reasoning && clip(reasoning, TEXT_LENGTH),
      toolCalls: parts.flatMap((p) => (p.kind === "tool-call" ? [{ id: p.id, name: p.name, args: p.args }] : [])),
    };
  });
};

// MCP tools are called as `mcp__<server>__<tool>` (Claude Code, Claude Agent SDK), while their spans carry the bare name.
const namedLike = (span: TrajectoryToolSpan, name: string) =>
  span.name === name ||
  span.name.endsWith(` ${name}`) ||
  span.name.endsWith(`.${name}`) ||
  (name.startsWith("mcp__") && name.endsWith(`__${span.name}`));

/**
 * Links each tool call to the TOOL span that ran it: first by call id, then, for the calls left, by the first unused
 * TOOL span with the call's name that started after the calling LLM span. A span whose call id matches no call (some
 * instrumentations mint their own) can still be linked by name. A call that matches nothing stays unlinked.
 */
export const linkToolCalls = (
  steps: TrajectoryStep[],
  llmSpans: TrajectoryLlmSpan[],
  toolSpans: TrajectoryToolSpan[]
): TrajectoryStep[] => {
  const startTimes = new Map(llmSpans.map((s) => [s.spanId, s.startTime]));
  const ordered = sortBy(steps, (s) => startTimes.get(s.spanId) ?? Infinity);
  const spansByTime = sortBy(toolSpans, (s) => s.startTime);
  const byCallId = new Map(spansByTime.flatMap((s) => (s.callId ? [[s.callId, s] as const] : [])));
  const used = new Set<string>();
  const links = new Map<TrajectoryToolCall, string>();

  for (const call of ordered.flatMap((s) => s.toolCalls)) {
    const span = call.id ? byCallId.get(call.id) : undefined;
    if (span && !used.has(span.spanId)) {
      used.add(span.spanId);
      links.set(call, span.spanId);
    }
  }
  for (const step of ordered) {
    const after = startTimes.get(step.spanId) ?? -Infinity;
    for (const call of step.toolCalls) {
      if (links.has(call)) continue;
      const span = spansByTime.find((s) => !used.has(s.spanId) && s.startTime >= after && namedLike(s, call.name));
      if (!span) continue;
      used.add(span.spanId);
      links.set(call, span.spanId);
    }
  }

  return steps.map((step) => ({
    ...step,
    toolCalls: step.toolCalls.map((call) => ({ ...call, spanId: links.get(call) })),
  }));
};

export const callKey = (step: TrajectoryStep, index: number) =>
  step.toolCalls[index].spanId ?? `${step.spanId}#${index}`;

/**
 * What to run through the span preview pipeline (`resolvePreviews`), keyed like its span ids: each output with text
 * as an LLM span, and each tool call's arguments as a TOOL span, named as the transcript names them so the cached
 * rendering keys carry over. A call without its TOOL span gets a key of its own.
 */
export const planTrajectoryPreviews = (
  steps: TrajectoryStep[],
  llmSpans: TrajectoryLlmSpan[],
  toolSpans: TrajectoryToolSpan[]
) => {
  const llmNames = new Map(llmSpans.map((s) => [s.spanId, s.name]));
  const toolNames = new Map(toolSpans.map((s) => [s.spanId, s.name]));
  const rawSpans: { spanId: string; data: string; name: string }[] = [];
  const spanTypes: Record<string, string> = {};

  for (const step of steps) {
    if (step.text) {
      rawSpans.push({ spanId: step.spanId, data: step.output, name: llmNames.get(step.spanId) ?? "" });
      spanTypes[step.spanId] = "LLM";
    }
    step.toolCalls.forEach((call, index) => {
      const key = callKey(step, index);
      const name = (call.spanId && toolNames.get(call.spanId)) || call.name;
      rawSpans.push({ spanId: key, data: JSON.stringify(call.args ?? {}), name });
      spanTypes[key] = "TOOL";
    });
  }
  return { rawSpans, spanTypes };
};

/** The transcript's previews and step details, from the pipeline's renders where it produced one. */
export const assembleTranscriptTrajectory = (
  steps: TrajectoryStep[],
  rendered: Record<string, string | null>
): TranscriptTrajectory => {
  const previews: TranscriptTrajectory["previews"] = {};
  const details: TranscriptTrajectory["details"] = {};

  for (const step of steps) {
    previews[step.spanId] = step.text ? rendered[step.spanId] || clip(step.text, TEXT_LENGTH) : "";
    const unlinked: TrajectoryStepDetails["toolCalls"] = [];
    step.toolCalls.forEach((call, index) => {
      const args = rendered[callKey(step, index)] || argsPreview(call.args);
      if (call.spanId) previews[call.spanId] = args;
      else unlinked.push({ name: call.name, args });
    });
    if (step.reasoning || unlinked.length > 0) {
      details[step.spanId] = { reasoning: step.reasoning, toolCalls: unlinked };
    }
  }
  return { previews, details };
};

/** One step on screen whose text the trajectory view wants rendered: its output's text, and its calls by index. */
export interface TrajectoryPreviewRequest {
  spanId: string;
  /** The LLM span's name, which the preview pipeline keys its cached templates on. */
  name: string;
  text: boolean;
  calls: { key: string; index: number; name: string }[];
}

/** The requested outputs and call arguments as the preview pipeline's spans, named as the transcript names them. */
export const planRequestedPreviews = (steps: TrajectoryStep[], requests: TrajectoryPreviewRequest[]) => {
  const stepsBySpan = new Map(steps.map((step) => [step.spanId, step]));
  const rawSpans: { spanId: string; data: string; name: string }[] = [];
  const spanTypes: Record<string, string> = {};
  for (const request of requests) {
    const step = stepsBySpan.get(request.spanId);
    if (!step) continue;
    if (request.text && step.text) {
      rawSpans.push({ spanId: step.spanId, data: step.output, name: request.name });
      spanTypes[step.spanId] = "LLM";
    }
    for (const { key, index, name } of request.calls) {
      const call = step.toolCalls[index];
      if (!call) continue;
      rawSpans.push({ spanId: key, data: JSON.stringify(call.args ?? {}), name });
      spanTypes[key] = "TOOL";
    }
  }
  return { rawSpans, spanTypes };
};

/**
 * The requested text, keyed like the trajectory view's items: each call's arguments (rendered, else as parsed), and an
 * output's text only where the render differs from the raw text the items already carry.
 */
export const trajectoryPreviews = (
  steps: TrajectoryStep[],
  requests: TrajectoryPreviewRequest[],
  rendered: Record<string, string | null>
): Record<string, string> => {
  const stepsBySpan = new Map(steps.map((step) => [step.spanId, step]));
  const previews: Record<string, string> = {};
  for (const request of requests) {
    const step = stepsBySpan.get(request.spanId);
    if (!step) continue;
    const text = request.text && step.text ? rendered[step.spanId] : null;
    if (text && step.text && text !== clip(step.text, TEXT_LENGTH)) previews[step.spanId] = text;
    for (const { key, index } of request.calls) {
      const call = step.toolCalls[index];
      if (call) previews[key] = rendered[key] || argsPreview(call.args);
    }
  }
  return previews;
};

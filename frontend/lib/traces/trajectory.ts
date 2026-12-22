import { isEqual, isPlainObject, sortBy } from "lodash";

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
  /** Inside or around another LLM span, which has the same output. */
  nested?: boolean;
}

/** A TOOL span of the trace, for linking the calls an LLM made to the spans that ran them. */
export interface TrajectoryToolSpan {
  spanId: string;
  name: string;
  callId?: string;
  startTime: number;
  /** What the tool ran with, to find its call without an id. */
  input?: unknown;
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
  /** The model's thinking. */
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

const INPUT_LENGTH = 240;

const startOf = (value: unknown) =>
  (typeof value === "string" ? value : (JSON.stringify(value) ?? "")).slice(0, INPUT_LENGTH + 1);

/** The start of a call's arguments on one line: a lone one as its value, several as `name: value`. */
export const argsStart = (call: TrajectoryToolCall): string => {
  const args = argsOf(call);
  const values = args ? Object.entries(args) : [["", call.args ?? ""] as const];
  const text = values.map(([name, value]) => (values.length > 1 ? `${name}: ` : "") + startOf(value)).join(", ");
  return clip(text.replace(/\s+/g, " ").trim(), INPUT_LENGTH);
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

/** A span's stored output, a JSON array of messages or a single one, as the rows the trajectory would hold for it. */
export const outputRowsOf = (spanId: string, output: string): TrajectoryOutputRow[] => {
  const parsed = output ? tryParse(output) : null;
  const messages = (Array.isArray(parsed) ? parsed : [parsed]).filter(Boolean);
  return messages.map((message, position) => ({ spanId, position, message: JSON.stringify(message) }));
};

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
    return {
      spanId,
      output: response ? ordered[0].message : `[${ordered.map((r) => r.message).join(",")}]`,
      text,
      reasoning: joinText(parts, "reasoning"),
      toolCalls: parts.flatMap((p) => (p.kind === "tool-call" ? [{ id: p.id, name: p.name, args: p.args }] : [])),
    };
  });
};

const isObject = (value: unknown): value is Record<string, unknown> => isPlainObject(value);

/** A call's arguments as an object; some providers send them as a JSON string. */
export const argsOf = (call: TrajectoryToolCall): Record<string, unknown> | undefined => {
  const args = typeof call.args === "string" ? tryParse(call.args) : call.args;
  return isObject(args) ? args : undefined;
};

// How the app-server shortens a string in a large input's preview (`traces/large_io.rs`).
const CUT = /…\[\+\d+ chars\]…/;

const isSame = (ran: unknown, passed: unknown) => {
  if (typeof ran !== "string" || typeof passed !== "string") return isEqual(ran, passed);
  const [start, end] = ran.split(CUT);
  return end === undefined ? ran === passed : passed.startsWith(start) && passed.endsWith(end);
};

const agree = (input: Record<string, unknown>, args: Record<string, unknown>) => {
  const shared = Object.keys(input).filter((key) => key in args);
  return shared.length > 0 && shared.every((key) => isSame(input[key], args[key]));
};

/**
 * Whether a TOOL span ran with a call's arguments. A span may leave out some the model passed (Claude Code drops
 * `description`), so the ones both have decide, or hold them one level down (OpenHands wraps them in `action`). Calls
 * without arguments match nothing.
 */
const ranWith = (input: unknown, call: TrajectoryToolCall) => {
  const args = argsOf(call);
  if (!args) return !!call.args && isEqual(input, call.args);
  if (!isObject(input)) return false;
  return agree(input, args) || Object.values(input).some((value) => isObject(value) && agree(value, args));
};

/**
 * Links each tool call to the TOOL span that ran it: by call id, else to the first unused span that started after the
 * calling LLM span and ran with the call's arguments. Names never decide: every framework picks its own, and parallel
 * calls of one tool share theirs. A call that matches nothing stays unlinked rather than guessed.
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
  const link = (call: TrajectoryToolCall, span: TrajectoryToolSpan | undefined) => {
    if (!span || used.has(span.spanId)) return;
    used.add(span.spanId);
    links.set(call, span.spanId);
  };

  for (const call of ordered.flatMap((s) => s.toolCalls)) if (call.id) link(call, byCallId.get(call.id));
  for (const step of ordered) {
    const after = startTimes.get(step.spanId) ?? -Infinity;
    for (const call of step.toolCalls) {
      if (links.has(call)) continue;
      link(
        call,
        spansByTime.find((s) => !used.has(s.spanId) && s.startTime >= after && ranWith(s.input, call))
      );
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
    // The transcript's row shows its text; thinking stands in when there is none.
    const reasoning = step.text || !step.reasoning ? null : clip(step.reasoning, TEXT_LENGTH);
    if (reasoning || unlinked.length > 0) {
      details[step.spanId] = { reasoning, toolCalls: unlinked };
    }
  }
  return { previews, details };
};

/** An LLM call's output to render for its row in the trajectory view. */
export interface TrajectoryPreviewRequest {
  spanId: string;
  /** The LLM span's name, which the preview pipeline keys its cached templates on. */
  name: string;
}

/** The requested outputs as the preview pipeline's spans. */
export const planRequestedPreviews = (steps: TrajectoryStep[], requests: TrajectoryPreviewRequest[]) => {
  const names = new Map(requests.map((request) => [request.spanId, request.name]));
  const rawSpans = steps.flatMap(({ spanId, text, output }) => {
    const name = names.get(spanId);
    return text && name !== undefined ? [{ spanId, data: output, name }] : [];
  });
  return { rawSpans, spanTypes: Object.fromEntries(rawSpans.map(({ spanId }) => [spanId, "LLM"])) };
};

/** The rendered outputs by span, only those the pipeline made something else of than their raw text. */
export const trajectoryPreviews = (
  steps: TrajectoryStep[],
  rendered: Record<string, string | null>
): Record<string, string> =>
  Object.fromEntries(
    steps.flatMap(({ spanId, text }) => {
      const preview = rendered[spanId];
      return preview && preview !== text ? [[spanId, preview] as const] : [];
    })
  );

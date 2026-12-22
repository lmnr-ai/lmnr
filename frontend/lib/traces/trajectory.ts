import { isEqual, isPlainObject, sortBy } from "lodash";

import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { processMessages } from "@/lib/spans/process-messages";
import { normalizeSpanPayload } from "@/lib/spans/turn";
import { normalizeMessage, type TurnPart } from "@/lib/spans/turn-parts";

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
  startTime: number;
  /** Inside or around another LLM span, which has the same output. */
  nested?: boolean;
}

/** A TOOL span of the trace, for linking the calls an LLM made to the spans that ran them. */
export interface TrajectoryToolSpan {
  spanId: string;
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
  text: string | null;
  /** The model's thinking. */
  reasoning: string | null;
  toolCalls: TrajectoryToolCall[];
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
  // Lists: a trace sent twice has two calls and two spans per id.
  const byCallId = Map.groupBy(spansByTime, (s) => s.callId);
  const used = new Set<string>();
  const links = new Map<TrajectoryToolCall, string>();
  const link = (call: TrajectoryToolCall, span: TrajectoryToolSpan | undefined) => {
    if (!span || used.has(span.spanId)) return;
    used.add(span.spanId);
    links.set(call, span.spanId);
  };

  for (const call of ordered.flatMap((s) => s.toolCalls)) if (call.id) link(call, byCallId.get(call.id)?.shift());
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

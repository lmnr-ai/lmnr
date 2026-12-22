import { sortBy } from "lodash";

import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { processMessages } from "@/lib/spans/process-messages";
import { canonicalRole, normalizeSpanPayload } from "@/lib/spans/turn";
import { normalizeMessage, preview, type TurnPart } from "@/lib/spans/turn-parts";
import {
  argsOf,
  argsStart,
  callKey,
  clip,
  joinText,
  outputRowsOf,
  TEXT_LENGTH,
  type TrajectoryLlmSpan,
  type TrajectoryStep,
  type TrajectoryToolCall,
  tryParse,
} from "@/lib/traces/trajectory";

/** A message of the trace's trajectory, as `trajectory_messages` returns it, in `message_index` order. */
export interface TrajectoryMessageRow {
  messageIndex: number;
  spanId: string;
  isOutput: boolean;
  /** Index in the span's input or output. */
  position: number;
  role: string;
  /** Raw JSON; "null" when the content is no longer stored, "" when it is too large to read. */
  message: string;
}

export interface TrajectoryUserItem {
  kind: "user";
  key: string;
  /** The LLM span the message first appeared in. */
  spanId: string;
  /** Index in that span's input, which the span view links as `#input-N`; unset when it is not known. */
  position?: number;
  text: string;
  /** The text is cut: opening it loads all of it. */
  isPartial?: boolean;
}

export interface TrajectoryLlmItem {
  kind: "llm";
  key: string;
  spanId: string;
  /** null when the LLM only called tools. */
  text: string | null;
  /** The start of the model's thinking. */
  reasoning: string | null;
  /** The text is cut: opening it loads all of it. */
  isPartial?: boolean;
  /** The thinking is cut: opening it loads all of it. */
  isReasoningPartial?: boolean;
  /** False for an assistant turn the trace only received as input, e.g. an earlier turn of its session. */
  isOutput: boolean;
  /** Its index in the span's input (an input-side turn, as on user items) or where its output starts. */
  position?: number;
}

/** A tool call, with its result when the trajectory holds one. */
export interface TrajectoryToolItem {
  kind: "tool";
  key: string;
  /** The LLM span that made the call. */
  llmSpanId: string;
  /** The TOOL span that ran the call. */
  spanId?: string;
  name: string;
  /** The start of its arguments; all of them load when the call opens. Left out when it has a `description`. */
  input?: string;
  /** For an output's call, its index in that output, to find its arguments by. */
  index?: number;
  /** What the model said the call is for, and the kind of agent it asked for. They title a subagent. */
  description?: string;
  agentType?: string;
  /** The provider's id of the call, which its result carries. */
  callId?: string;
  /** The size of the TOOL span's output in characters. The output itself loads when the call opens. */
  outputLength?: number;
}

export type TrajectoryItem = TrajectoryUserItem | TrajectoryLlmItem | TrajectoryToolItem;

export interface TrajectoryView {
  items: TrajectoryItem[];
}

const USER_TEXT_LENGTH = 4000;
const REASONING_LENGTH = 400;
const DESCRIPTION_LENGTH = 200;
const TOO_LARGE = "This message is too large to show here. Click to open it.";

/** What a row holds of an LLM call's text and thinking: the start of long ones. */
const startOfMessage = (text: string | null, reasoning: string | null) => ({
  text: text && clip(text, TEXT_LENGTH),
  reasoning: reasoning && clip(reasoning, REASONING_LENGTH),
  ...(text && text.length > TEXT_LENGTH && { isPartial: true }),
  ...(reasoning && reasoning.length > REASONING_LENGTH && { isReasoningPartial: true }),
});

/**
 * Adds the outputs that repeat an earlier message word for word (a lead passing on its subagent's answer): the
 * trajectory keeps such a message once, under the span that wrote it first. Each goes before the first message of a
 * later span.
 */
export const withRepeatedOutputs = (
  rows: TrajectoryMessageRow[],
  repeated: { spanId: string; output: string }[],
  llmSpans: TrajectoryLlmSpan[]
): TrajectoryMessageRow[] => {
  const startTimes = new Map(llmSpans.map((span) => [span.spanId, span.startTime]));
  const startOf = (spanId: string) => startTimes.get(spanId) ?? -Infinity;
  const out = [...rows];
  for (const { spanId, output } of sortBy(repeated, (r) => startOf(r.spanId))) {
    const later = out.findIndex((row) => startOf(row.spanId) > startOf(spanId));
    out.splice(
      later < 0 ? out.length : later,
      0,
      ...outputRowsOf(spanId, output).map((row) => ({
        ...row,
        messageIndex: -1,
        isOutput: true,
        role: "assistant",
      }))
    );
  }
  return out;
};

/** Consecutive messages of one span and side, parsed together: detection needs the whole payload. */
const segmentsOf = (rows: TrajectoryMessageRow[]) => {
  const segments: TrajectoryMessageRow[][] = [];
  for (const row of rows) {
    if (row.message === "null") continue;
    const last = segments.at(-1);
    // A message too large to read stands alone.
    const isRead = row.message !== "" && last?.[0].message !== "";
    if (last && isRead && last[0].spanId === row.spanId && last[0].isOutput === row.isOutput) last.push(row);
    else segments.push([row]);
  }
  return segments;
};

/**
 * The trajectory view's rows, in conversation order: user messages, each LLM call's output, and each tool call right
 * after the output that made it. Outputs come from `steps` (calls linked to their TOOL spans). Inputs are
 * what the query keeps of each span's new input: user turns and assistant turns the call was sent (a prefill). Tool results are left out, also where they came
 * in a user message.
 */
export const buildTrajectoryItems = (rows: TrajectoryMessageRow[], steps: TrajectoryStep[]): TrajectoryItem[] => {
  const stepsBySpan = new Map(steps.map((step) => [step.spanId, step]));
  const emitted = new Set<string>();
  const items: TrajectoryItem[] = [];

  const addCall = (key: string, llmSpanId: string, call: TrajectoryToolCall, index?: number) => {
    const item: TrajectoryToolItem = { kind: "tool", key, llmSpanId, name: call.name };
    if (index !== undefined) item.index = index;
    if (call.spanId) item.spanId = call.spanId;
    if (call.id) item.callId = call.id;
    const { description, subagent_type: agentType } = argsOf(call) ?? {};
    if (typeof description === "string" && description) item.description = clip(description, DESCRIPTION_LENGTH);
    else item.input = argsStart(call);
    if (typeof agentType === "string" && agentType) item.agentType = agentType;
    items.push(item);
  };

  const addInput = (
    key: string,
    spanId: string,
    position: number | undefined,
    role: string | undefined,
    parts: TurnPart[]
  ) => {
    if (role === "tool") return;
    const text = joinText(parts, "text");
    if (role === "assistant") {
      const reasoning = joinText(parts, "reasoning");
      const calls = parts.filter((part) => part.kind === "tool-call");
      if (text || reasoning || calls.length > 0) {
        items.push({
          kind: "llm",
          key,
          spanId,
          ...startOfMessage(text, reasoning),
          isOutput: false,
          position,
        });
      }
      calls.forEach((call, i) => addCall(`${key}#${i}`, spanId, call));
    } else if (text && role !== "system") {
      items.push({
        kind: "user",
        key,
        spanId,
        position,
        text: clip(text, USER_TEXT_LENGTH),
        ...(text.length > USER_TEXT_LENGTH && { isPartial: true }),
      });
    }
  };

  for (const segment of segmentsOf(rows)) {
    const { spanId, isOutput, position, messageIndex, role: storedRole, message } = segment[0];
    if (message === "") {
      if (storedRole === "tool" || (isOutput && (stepsBySpan.has(spanId) || emitted.has(spanId)))) continue;
      if (isOutput) emitted.add(spanId);
      const note = { key: isOutput ? spanId : `${spanId}:${messageIndex}`, spanId, position, text: TOO_LARGE };
      items.push(
        storedRole === "assistant" ? { kind: "llm", reasoning: null, isOutput, ...note } : { kind: "user", ...note }
      );
      continue;
    }
    if (isOutput) {
      const step = stepsBySpan.get(spanId);
      if (!step || emitted.has(spanId)) continue;
      emitted.add(spanId);
      items.push({
        kind: "llm",
        key: spanId,
        spanId,
        ...startOfMessage(step.text, step.reasoning),
        isOutput: true,
        position,
      });
      step.toolCalls.forEach((call, i) => addCall(callKey(step, i), spanId, call, i));
      continue;
    }

    const parsed = processMessages(segment.map((row) => normalizeSpanPayload(tryParse(row.message))));
    // The producer's roles tell tool results from user turns; they line up when every message parsed as one.
    const aligned = parsed.messages.length === segment.length;
    parsed.messages.forEach((raw, i) => {
      const row = segment[aligned ? i : 0];
      const key = aligned ? `${spanId}:${row.messageIndex}` : `${spanId}:${row.messageIndex}:${i}`;
      const normalized = normalizeMessage(parsed, i);
      const role = aligned && row.role !== "other" ? row.role : canonicalRole(normalized?.role);
      const position = aligned ? row.position : undefined;
      // Images, files and other content the parts can't show: a one-line summary.
      const parts: TurnPart[] = normalized?.parts ?? [{ kind: "text", text: tryHeuristicPreview(raw) ?? preview(raw) }];
      addInput(key, spanId, position, role, parts);
    });
  }
  return items;
};

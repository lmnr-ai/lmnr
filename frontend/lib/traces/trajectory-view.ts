import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { processMessages } from "@/lib/spans/process-messages";
import { canonicalRole, normalizeSpanPayload } from "@/lib/spans/turn";
import { normalizeMessage, preview, type TurnPart } from "@/lib/spans/turn-parts";
import {
  argsPreview,
  callKey,
  clip,
  joinText,
  TEXT_LENGTH,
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
}

export interface TrajectoryLlmItem {
  kind: "llm";
  key: string;
  spanId: string;
  /** null when the LLM only called tools. */
  text: string | null;
  /** The model's thinking, kept only when it wrote no text. */
  reasoning: string | null;
  /** False for an assistant turn the trace only received as input, e.g. an earlier turn of its session. */
  isOutput: boolean;
  /** For an input-side turn: its index in the span's input, as on user items. */
  position?: number;
}

/** A tool call; its result is on the TOOL span, so the view does not carry it. */
export interface TrajectoryToolItem {
  kind: "tool";
  key: string;
  /** The LLM span that made the call. */
  llmSpanId: string;
  /** The TOOL span that ran the call. */
  spanId?: string;
  name: string;
  /**
   * The call's arguments. An output's calls come without them: the previews request renders them (`withPreviews`),
   * and "" means it returned none. Unset means not loaded yet.
   */
  input?: string;
  /** For an output's call, its index in that output, which the previews request names it by. */
  index?: number;
}

export type TrajectoryItem = TrajectoryUserItem | TrajectoryLlmItem | TrajectoryToolItem;

export interface TrajectoryView {
  items: TrajectoryItem[];
}

const USER_TEXT_LENGTH = 4000;

/** Consecutive messages of one span and side, parsed together: detection needs the whole payload. */
const segmentsOf = (rows: TrajectoryMessageRow[]) => {
  const segments: TrajectoryMessageRow[][] = [];
  for (const row of rows) {
    if (row.message === "null" || row.message === "") continue;
    const last = segments.at(-1);
    if (last && last[0].spanId === row.spanId && last[0].isOutput === row.isOutput) last.push(row);
    else segments.push([row]);
  }
  return segments;
};

/**
 * The trajectory view's rows, in conversation order: user messages, each LLM call's output, and each tool call right
 * after the output that made it. Outputs come from `steps` (calls linked to their TOOL spans) as raw text and their
 * calls without arguments; `withPreviews` fills in the rendered text once the previews request returns. Inputs are what the
 * query keeps of each span's new
 * input: user turns and assistant turns the call was sent (a prefill). Tool results are skipped: spans stored before
 * message roles carry them as `user` messages, so the query's role filter alone does not drop them.
 */
export const buildTrajectoryItems = (rows: TrajectoryMessageRow[], steps: TrajectoryStep[]): TrajectoryItem[] => {
  const stepsBySpan = new Map(steps.map((step) => [step.spanId, step]));
  const emitted = new Set<string>();
  const items: TrajectoryItem[] = [];

  const addCall = (key: string, llmSpanId: string, call: TrajectoryToolCall, input?: string, index?: number) => {
    const item: TrajectoryToolItem = { kind: "tool", key, llmSpanId, name: call.name };
    if (input) item.input = input;
    if (index !== undefined) item.index = index;
    if (call.spanId) item.spanId = call.spanId;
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
      const reasoning = text ? null : joinText(parts, "reasoning");
      const calls = parts.filter((part) => part.kind === "tool-call");
      if (text || reasoning || calls.length > 0) {
        items.push({
          kind: "llm",
          key,
          spanId,
          text: text && clip(text, TEXT_LENGTH),
          reasoning: reasoning && clip(reasoning, TEXT_LENGTH),
          isOutput: false,
          position,
        });
      }
      calls.forEach((call, i) => addCall(`${key}#${i}`, spanId, call, argsPreview(call.args)));
    } else if (text && role !== "system") {
      items.push({ kind: "user", key, spanId, position, text: clip(text, USER_TEXT_LENGTH) });
    }
  };

  for (const segment of segmentsOf(rows)) {
    const { spanId, isOutput } = segment[0];
    if (isOutput) {
      const step = stepsBySpan.get(spanId);
      if (!step || emitted.has(spanId)) continue;
      emitted.add(spanId);
      const text = step.text && clip(step.text, TEXT_LENGTH);
      items.push({ kind: "llm", key: spanId, spanId, text, reasoning: step.reasoning, isOutput: true });
      step.toolCalls.forEach((call, i) => {
        const key = callKey(step, i);
        addCall(key, spanId, call, undefined, i);
      });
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

/** The items with the rendered text loaded so far (`trajectoryPreviews`, keyed like the items). Others keep identity. */
export const withPreviews = (items: TrajectoryItem[], previews: Record<string, string>): TrajectoryItem[] =>
  items.map((item) => {
    if (!(item.key in previews)) return item;
    const text = previews[item.key];
    if (item.kind === "tool" && item.input === undefined) return { ...item, input: text };
    if (item.kind === "llm" && item.isOutput && item.text && text && text !== item.text) return { ...item, text };
    return item;
  });

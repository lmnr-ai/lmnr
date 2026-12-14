import { findLastIndex, isPlainObject } from "lodash";

import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { processMessages } from "@/lib/spans/process-messages";
import { canonicalRole, normalizeSpanPayload, segmentMessageRole } from "@/lib/spans/turn";
import { normalizeMessage, preview, type TurnPart } from "@/lib/spans/turn-parts";

export type TrajectoryRole = "system" | "user" | "assistant" | "tool" | "tool_definitions" | "other";

/** One element of the `trajectories.trajectory` JSON array (ClickHouse migration 95). */
export interface TrajectoryElement {
  span_id: string;
  is_output: boolean;
  position: number;
  role: TrajectoryRole;
  message: unknown;
}

export interface TrajectoryMessage {
  /** The LLM span the message first appeared in. */
  spanId: string;
  isOutput: boolean;
  /** Index in that span's input or output. */
  position: number;
  role: TrajectoryRole;
  /** The message as the instrumentation sent it. */
  message: unknown;
}

/** Roles the view never shows. The API query already drops them; tool results answer calls the steps show. */
const HIDDEN_ROLES = new Set<TrajectoryRole>(["system", "tool_definitions", "tool"]);

export const parseTrajectory = (elements: TrajectoryElement[]): TrajectoryMessage[] =>
  elements
    .filter((e) => !HIDDEN_ROLES.has(e.role))
    .map((e) => ({
      spanId: e.span_id,
      isOutput: e.is_output,
      position: e.position,
      role: e.role,
      message: e.message,
    }));

/**
 * Whether the trajectory misses much of what the trace's LLM calls exchanged, so the transcript is worth offering:
 * nothing readable (content no longer stored), or messages from fewer than half of the calls. Every call adds at
 * least its output unless it repeats an earlier one, so a healthy trajectory references most calls.
 */
export const isTrajectoryIncomplete = (messages: TrajectoryMessage[], llmCalls: number): boolean => {
  if (llmCalls === 0) return false;
  const spans = new Set(messages.filter((m) => m.message !== null).map((m) => m.spanId));
  return spans.size === 0 || spans.size * 2 < llmCalls;
};

/** Subagent a span ran in, from `computeSubagentGroups`. */
export interface TrajectorySpanGroup {
  groupId: string;
  name: string;
  /** The TOOL span that ran the subagent, called by a step of the parent agent. */
  toolSpanId: string;
}

/** A TOOL span of the trace, for linking the calls a step made to the spans that ran them. */
export interface TrajectoryToolSpan {
  spanId: string;
  name: string;
  callId?: string;
  startTime: number;
}

export interface TrajectoryToolCall {
  name: string;
  /** One-line summary of the arguments. */
  args: string;
  /** The TOOL span that ran the call, when one matches. */
  spanId?: string;
}

interface GroupPlacement {
  /** Set when the row's span ran inside a subagent. */
  group?: TrajectorySpanGroup;
  /** Last row of an open subagent card, where the card closes. */
  groupEnd: boolean;
}

export type TrajectoryRow =
  | { kind: "input"; key: string; text: string }
  | { kind: "history"; key: string; count: number; expanded: boolean }
  | { kind: "history-message"; key: string; role: string; text: string }
  | {
      kind: "group";
      key: string;
      group: TrajectorySpanGroup;
      expanded: boolean;
      /** Previews of the subagent's first user message and of its last output. */
      input: string | null;
      output: string | null;
    }
  | (GroupPlacement & { kind: "user"; key: string; spanId: string; text: string })
  | (GroupPlacement & {
      kind: "step";
      key: string;
      spanId: string;
      /** The step's output text; null when it only called tools. */
      text: string | null;
      /** The model's thinking, shown when the step has no text. */
      reasoning: string | null;
      toolCalls: TrajectoryToolCall[];
    });

type GroupRow = Extract<TrajectoryRow, { kind: "group" }>;
type ChildRow = Extract<TrajectoryRow, { kind: "user" | "step" }>;

/** The trajectory as rows, before the history fold and the subagent cards are applied. */
export interface TrajectoryOutline {
  history: Extract<TrajectoryRow, { kind: "history-message" }>[];
  input: string | null;
  /** The main agent's rows, with one card row per subagent at the position of its first row. */
  rows: (ChildRow | Omit<GroupRow, "expanded">)[];
  /** Each subagent's rows, in order. */
  groups: Map<string, ChildRow[]>;
}

export interface TrajectoryContext {
  /** The trace's agent input, extracted at ingestion. */
  agentInput: string | null;
  spanGroups: Map<string, TrajectorySpanGroup>;
  /** By start time. */
  toolSpans: TrajectoryToolSpan[];
  spanStartTimes: Map<string, number>;
}

const TEXT_LENGTH = 2000;
const PREVIEW_LENGTH = 300;

const clip = (text: string, length: number) => (text.length > length ? `${text.slice(0, length)}…` : text);

const fallbackText = (message: unknown): string | null => {
  const text = tryHeuristicPreview(message);
  return text ? clip(text, TEXT_LENGTH) : null;
};

const joinText = (parts: TurnPart[], kind: "text" | "reasoning" = "text"): string | null => {
  const text = parts.flatMap((p) => (p.kind === kind && p.text.trim() ? [p.text.trim()] : [])).join("\n\n");
  return text ? clip(text, TEXT_LENGTH) : null;
};

/** Messages of one span side parsed together: detection needs the whole payload (an OpenAI choice only parses as part of an output). */
const parseRun = (run: TrajectoryMessage[]) => {
  const segment = processMessages(run.map((m) => normalizeSpanPayload(m.message)));
  // Formats can merge or split items, so the view's roles only line up when the counts do.
  const aligned = segment.messages.length === run.length;
  return segment.messages.map((raw, index) => ({
    role: aligned && run[index].role !== "other" ? run[index].role : canonicalRole(segmentMessageRole(segment, index)),
    parts: normalizeMessage(segment, index)?.parts ?? null,
    raw,
  }));
};

/** A lone argument reads as its value, flat arguments as `key: value` pairs; anything nested gets the heuristic. */
const argsPreview = (args: unknown): string => {
  if (isPlainObject(args)) {
    const entries = Object.entries(args as Record<string, unknown>);
    if (entries.length === 1 && typeof entries[0][1] === "string") return preview(entries[0][1]);
    if (entries.length > 0 && entries.every(([, v]) => v === null || typeof v !== "object")) {
      return preview(entries.map(([k, v]) => `${k}: ${v}`).join(", "));
    }
  }
  return tryHeuristicPreview(args) ?? preview(args);
};

// Claude Code wraps the context it injects into user turns (reminders, background-task notifications) in this tag.
const SYSTEM_REMINDER = /<system-reminder>[\s\S]*?<\/system-reminder>/g;

const withoutReminders = (text: string) => text.replace(SYSTEM_REMINDER, "").trim();

/**
 * A user message as the view shows it: what the user wrote, without injected reminders. Null when nothing is left, or
 * when it carries tool results (they answer the step's calls).
 */
const userText = (parts: TurnPart[] | null, raw: unknown): string | null => {
  if (parts?.some((p) => p.kind === "tool-result")) return null;
  const text = parts
    ? parts
        .flatMap((p) => (p.kind === "text" ? [withoutReminders(p.text)] : []))
        .filter(Boolean)
        .join("\n\n")
    : withoutReminders(tryHeuristicPreview(raw) ?? "");
  return text ? clip(text, TEXT_LENGTH) : null;
};

/**
 * Index of the first message of this trace's own run: the last user message before the first output, with the user
 * messages right before it. Anything earlier is conversation history the first call replayed (earlier traces of a
 * session, or history the app resent).
 */
export const trajectoryRunStart = (messages: TrajectoryMessage[]): number => {
  const firstOutput = messages.findIndex((m) => m.isOutput);
  if (firstOutput <= 0) return 0;
  let start = findLastIndex(messages, (m) => m.role === "user", firstOutput - 1);
  if (start <= 0) return 0;
  while (start > 0 && messages[start - 1].role === "user") start--;
  return start;
};

/** Links each call to the TOOL span that ran it: by call id, else the next unused span with its name. */
const toolSpanMatcher = (toolSpans: TrajectoryToolSpan[]) => {
  const used = new Set<string>();
  const byCallId = new Map(toolSpans.flatMap((s) => (s.callId ? [[s.callId, s] as const] : [])));
  const namedLike = (span: TrajectoryToolSpan, name: string) =>
    span.name === name || span.name.endsWith(` ${name}`) || span.name.endsWith(`.${name}`);

  return (call: { id?: string; name: string }, after: number | undefined): string | undefined => {
    const byId = call.id ? byCallId.get(call.id) : undefined;
    const span =
      byId && !used.has(byId.spanId)
        ? byId
        : toolSpans.find(
            (s) =>
              !used.has(s.spanId) &&
              !s.callId &&
              namedLike(s, call.name) &&
              (after === undefined || s.startTime >= after)
          );
    if (!span) return undefined;
    used.add(span.spanId);
    return span.spanId;
  };
};

/**
 * Splits the trajectory into the agent input, one step per LLM call (its output text, or its thinking when it has no
 * text, and its tool calls), and the user messages that arrived between steps. A subagent's rows are collected under one card, placed where its first row
 * would be, so parallel subagents whose calls interleave still get one card each.
 */
export const buildTrajectoryOutline = (
  messages: TrajectoryMessage[],
  context: TrajectoryContext
): TrajectoryOutline => {
  const { spanGroups } = context;
  const runStart = trajectoryRunStart(messages);
  const matchToolSpan = toolSpanMatcher(context.toolSpans);

  // Claude Code moves `cache_control` to the newest message on every call, so a user message it resends hashes
  // differently and comes back as a new message. Each agent shows a text once, counting the copies the view hides
  // (folded history, the opening task).
  const seenUserTexts = new Set<string>();
  const markSeen = (group: TrajectorySpanGroup | undefined, text: string): boolean => {
    const key = `${group?.groupId ?? ""}\u0000${text}`;
    if (seenUserTexts.has(key)) return false;
    seenUserTexts.add(key);
    return true;
  };

  const history: TrajectoryOutline["history"] = [];
  const historyRuns = runsOf(messages.slice(0, runStart));
  for (const run of historyRuns) {
    const group = spanGroups.get(run[0].spanId);
    parseRun(run).forEach((m, index) => {
      if (m.role !== "user" && m.role !== "assistant") return;
      const text = m.role === "user" ? userText(m.parts, m.raw) : m.parts ? joinText(m.parts) : fallbackText(m.raw);
      if (!text) return;
      if (m.role === "user") markSeen(group, text);
      history.push({
        kind: "history-message",
        key: `history-${run[0].spanId}-${run[0].position + index}`,
        role: m.role,
        text,
      });
    });
  }

  // The task: the user messages that open the main agent's run. The input row shows the trace's agent input instead:
  // the first call is not always the agent's (Claude Code names the conversation first).
  const firstMainOutput = messages.findIndex((m, i) => i >= runStart && m.isOutput && !spanGroups.has(m.spanId));
  const taskEnd = firstMainOutput < 0 ? messages.length : firstMainOutput;
  const isTask = (m: TrajectoryMessage, index: number) =>
    index >= runStart && index < taskEnd && !spanGroups.has(m.spanId);

  const rows: TrajectoryOutline["rows"] = [];
  const groups = new Map<string, ChildRow[]>();

  const push = (row: ChildRow, group: TrajectorySpanGroup | undefined) => {
    if (!group) {
      rows.push(row);
      return;
    }
    let bucket = groups.get(group.groupId);
    if (!bucket) {
      bucket = [];
      groups.set(group.groupId, bucket);
      rows.push({ kind: "group", key: group.groupId, group, input: null, output: null });
    }
    bucket.push({ ...row, group });
  };

  let index = runStart;
  for (const run of runsOf(messages.slice(runStart))) {
    const { spanId, isOutput } = run[0];
    const group = spanGroups.get(spanId);
    const parsed = parseRun(run);

    if (isOutput) {
      const parts = parsed.flatMap((m) => m.parts ?? []);
      const unparsed = parsed.filter((m) => !m.parts).map((m) => fallbackText(m.raw));
      const text = [joinText(parts), ...unparsed].filter(Boolean).join("\n\n") || null;
      const reasoning = text ? null : joinText(parts, "reasoning");
      const after = context.spanStartTimes.get(spanId);
      const toolCalls = parts.flatMap((p) =>
        p.kind === "tool-call" ? [{ name: p.name, args: argsPreview(p.args), spanId: matchToolSpan(p, after) }] : []
      );
      push(
        { kind: "step", key: `step-${spanId}-${run[0].position}`, spanId, text, reasoning, toolCalls, groupEnd: false },
        group
      );
    } else {
      parsed.forEach((m, offset) => {
        if (m.role !== "user") return;
        const text = userText(m.parts, m.raw);
        if (!text || !markSeen(group, text) || isTask(run[0], index)) return;
        push({ kind: "user", key: `user-${spanId}-${run[0].position + offset}`, spanId, text, groupEnd: false }, group);
      });
    }
    index += run.length;
  }

  for (const row of rows) {
    if (row.kind !== "group") continue;
    const bucket = groups.get(row.group.groupId) ?? [];
    const firstInput = bucket.find((r) => r.kind === "user");
    const lastStep = bucket.findLast((r) => r.kind === "step");
    row.input = firstInput ? clip(firstInput.text, PREVIEW_LENGTH) : null;
    row.output = lastStep ? clip(stepSummary(lastStep), PREVIEW_LENGTH) : null;
  }

  return { history, input: context.agentInput || null, rows: afterSpawningSteps(rows), groups };
};

/**
 * Moves each subagent card right after the step whose tool call ran it. Instrumentations parse tool calls while the
 * model still streams, so a subagent can start, and even finish a call, before the step that spawned it ends. A card
 * whose spawning call is not linked to its TOOL span stays where its first row is.
 */
const afterSpawningSteps = (rows: TrajectoryOutline["rows"]): TrajectoryOutline["rows"] => {
  const stepByToolSpan = new Map<string, string>();
  for (const row of rows) {
    if (row.kind !== "step") continue;
    for (const call of row.toolCalls) if (call.spanId) stepByToolSpan.set(call.spanId, row.key);
  }
  const cardsAfter = new Map<string, Omit<GroupRow, "expanded">[]>();
  for (const row of rows) {
    const stepKey = row.kind === "group" ? stepByToolSpan.get(row.group.toolSpanId) : undefined;
    if (row.kind === "group" && stepKey) cardsAfter.set(stepKey, [...(cardsAfter.get(stepKey) ?? []), row]);
  }
  if (cardsAfter.size === 0) return rows;
  const placed: TrajectoryOutline["rows"] = [];
  for (const row of rows) {
    if (row.kind === "group" && stepByToolSpan.has(row.group.toolSpanId)) continue;
    placed.push(row);
    if (row.kind === "step") placed.push(...(cardsAfter.get(row.key) ?? []));
  }
  return placed;
};

const stepSummary = (step: Extract<TrajectoryRow, { kind: "step" }>) =>
  step.text ?? (step.toolCalls.map((c) => `${c.name}(${c.args})`).join(", ") || step.reasoning || "");

/** Consecutive messages of one span side. */
const runsOf = (messages: TrajectoryMessage[]): TrajectoryMessage[][] => {
  const runs: TrajectoryMessage[][] = [];
  for (const m of messages) {
    const last = runs.at(-1);
    if (last && last[0].spanId === m.spanId && last[0].isOutput === m.isOutput) last.push(m);
    else runs.push([m]);
  }
  return runs;
};

/** Rows to render: the history fold, the input, then the steps, with each open subagent's rows under its card. */
export const flattenTrajectory = (
  outline: TrajectoryOutline,
  showHistory: boolean,
  expandedGroups: ReadonlySet<string>
): TrajectoryRow[] => {
  const rows: TrajectoryRow[] = [];
  if (outline.history.length > 0) {
    rows.push({ kind: "history", key: "history", count: outline.history.length, expanded: showHistory });
    if (showHistory) rows.push(...outline.history);
  }
  if (outline.input) rows.push({ kind: "input", key: "input", text: outline.input });

  for (const row of outline.rows) {
    if (row.kind !== "group") {
      rows.push(row);
      continue;
    }
    const expanded = expandedGroups.has(row.group.groupId);
    rows.push({ ...row, expanded });
    if (!expanded) continue;
    const bucket = outline.groups.get(row.group.groupId) ?? [];
    bucket.forEach((child, i) => rows.push({ ...child, groupEnd: i === bucket.length - 1 }));
  }
  return rows;
};

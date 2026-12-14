import { findLastIndex } from "lodash";

import { tryHeuristicPreview } from "@/lib/actions/spans/previews/heuristic";
import { type ProcessedMessages, processMessages } from "@/lib/spans/process-messages";
import { canonicalRole, normalizeSpanPayload, segmentMessageRole } from "@/lib/spans/turn";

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

/** Tool definitions are left out: the trajectory shows the conversation only. */
export const parseTrajectory = (elements: TrajectoryElement[]): TrajectoryMessage[] =>
  elements
    .filter((e) => e.role !== "tool_definitions")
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
}

interface RowPlacement {
  spanId: string;
  isOutput: boolean;
  /** Set when the message's span ran inside a subagent. */
  group?: TrajectorySpanGroup;
  /** Last row of a run of rows in the same subagent, where its card closes. */
  groupEnd: boolean;
}

export type TrajectoryRow =
  | { kind: "history"; key: string; count: number; expanded: boolean }
  | {
      kind: "group";
      key: string;
      group: TrajectorySpanGroup;
      expanded: boolean;
      /** Preview of the subagent's first user message and of its last output. */
      input: string | null;
      output: string | null;
    }
  | (RowPlacement & {
      kind: "message";
      key: string;
      role?: string;
      /** The run of messages this one was parsed with, so provider detection sees a whole payload. */
      segment: ProcessedMessages;
      localIndex: number;
    });

const PREVIEW_LENGTH = 300;

const previewText = (message: unknown): string | null => {
  const text = tryHeuristicPreview(message);
  return text === null ? null : text.slice(0, PREVIEW_LENGTH);
};

/** Each subagent's first user message and last output, for its collapsed card. */
const groupPreviews = (messages: TrajectoryMessage[], spanGroups: Map<string, TrajectorySpanGroup>) => {
  const previews = new Map<string, { input?: unknown; output?: unknown }>();
  for (const m of messages) {
    const group = spanGroups.get(m.spanId);
    if (!group) continue;
    const entry = previews.get(group.groupId) ?? {};
    if (m.isOutput) entry.output = m.message;
    else if (m.role === "user" && entry.input === undefined) entry.input = m.message;
    previews.set(group.groupId, entry);
  }
  return previews;
};

/**
 * Index of the first message of this trace's own run: the last user message before the first output, with the user
 * and system messages right before it. Anything earlier is conversation history the first call replayed (earlier
 * traces of a session, or history the app resent).
 */
export const trajectoryRunStart = (messages: TrajectoryMessage[]): number => {
  const firstOutput = messages.findIndex((m) => m.isOutput);
  if (firstOutput <= 0) return 0;
  let start = findLastIndex(messages, (m) => m.role === "user", firstOutput - 1);
  if (start <= 0) return 0;
  while (start > 0 && (messages[start - 1].role === "user" || messages[start - 1].role === "system")) start--;
  return start;
};

/** History rows the fold hides: system prompts stay visible. */
export const isFoldedHistory = (message: TrajectoryMessage, index: number, runStart: number) =>
  index < runStart && message.role !== "system";

/**
 * Rows to render. Consecutive messages of one span side are parsed together: input and output formats differ, and
 * detection needs the whole payload (an OpenAI choice only parses as part of an output).
 */
export const buildTrajectoryRows = (
  messages: TrajectoryMessage[],
  spanGroups: Map<string, TrajectorySpanGroup>,
  showHistory: boolean,
  expandedGroups: ReadonlySet<string>
): TrajectoryRow[] => {
  const runStart = trajectoryRunStart(messages);
  const historyCount = messages.filter((m, i) => isFoldedHistory(m, i, runStart)).length;
  const previews = groupPreviews(messages, spanGroups);

  const rows: TrajectoryRow[] = [];
  let historyRowAdded = false;
  let previousGroupId: string | undefined;

  let i = 0;
  while (i < messages.length) {
    const m = messages[i];
    if (isFoldedHistory(m, i, runStart)) {
      if (!historyRowAdded) {
        rows.push({ kind: "history", key: "history", count: historyCount, expanded: showHistory });
        historyRowAdded = true;
        previousGroupId = undefined;
      }
      if (!showHistory) {
        i++;
        continue;
      }
    }

    // A segment never crosses the history boundary, so folding hides whole segments.
    const folded = isFoldedHistory(m, i, runStart);
    let end = i + 1;
    while (
      end < messages.length &&
      messages[end].spanId === m.spanId &&
      messages[end].isOutput === m.isOutput &&
      isFoldedHistory(messages[end], end, runStart) === folded
    ) {
      end++;
    }

    const group = spanGroups.get(m.spanId);
    const expanded = !!group && expandedGroups.has(group.groupId);
    // Each run of a subagent's messages opens with its card; the messages follow only while it is expanded.
    if (group && group.groupId !== previousGroupId) {
      const preview = previews.get(group.groupId);
      rows.push({
        kind: "group",
        key: `group-${i}`,
        group,
        expanded,
        input: previewText(preview?.input),
        output: previewText(preview?.output),
      });
    }
    previousGroupId = group?.groupId;
    if (group && !expanded) {
      i = end;
      continue;
    }

    const slice = messages.slice(i, end);
    const segment = processMessages(slice.map((s) => normalizeSpanPayload(s.message)));
    // Formats can merge or split items, so the view's roles only line up when the counts do.
    const aligned = segment.messages.length === slice.length;
    segment.messages.forEach((_, localIndex) => {
      rows.push({
        kind: "message",
        key: `${i}-${localIndex}`,
        role:
          aligned && slice[localIndex].role !== "other"
            ? slice[localIndex].role
            : canonicalRole(segmentMessageRole(segment, localIndex)),
        segment,
        localIndex,
        spanId: m.spanId,
        isOutput: m.isOutput,
        group,
        groupEnd: false,
      });
    });
    i = end;
  }

  rows.forEach((row, index) => {
    if (row.kind !== "message" || !row.group) return;
    const next = rows[index + 1];
    row.groupEnd = next?.kind !== "message" || next.group?.groupId !== row.group.groupId;
  });
  return rows;
};

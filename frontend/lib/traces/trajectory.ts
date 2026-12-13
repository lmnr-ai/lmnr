import { findLastIndex } from "lodash";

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

export const parseTrajectory = (elements: TrajectoryElement[]): TrajectoryMessage[] =>
  elements.map((e) => ({
    spanId: e.span_id,
    isOutput: e.is_output,
    position: e.position,
    role: e.role,
    message: e.message,
  }));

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
  /** First row of a run of rows in the same subagent. */
  groupStart: boolean;
}

export type TrajectoryRow =
  | { kind: "history"; key: string; count: number; expanded: boolean }
  | (RowPlacement & { kind: "tools"; key: string; definitions: unknown })
  | (RowPlacement & {
      kind: "message";
      key: string;
      role?: string;
      /** The run of messages this one was parsed with, so provider detection sees a whole payload. */
      segment: ProcessedMessages;
      localIndex: number;
    });

const isContext = (role: TrajectoryRole) => role === "system" || role === "tool_definitions";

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
  while (start > 0 && (messages[start - 1].role === "user" || isContext(messages[start - 1].role))) start--;
  return start;
};

/** History rows the fold hides: system prompts and tool definitions stay visible. */
export const isFoldedHistory = (message: TrajectoryMessage, index: number, runStart: number) =>
  index < runStart && !isContext(message.role);

/**
 * Rows to render. Consecutive messages of one span side are parsed together: input and output formats differ, and
 * detection needs the whole payload (an OpenAI choice only parses as part of an output).
 */
export const buildTrajectoryRows = (
  messages: TrajectoryMessage[],
  spanGroups: Map<string, TrajectorySpanGroup>,
  showHistory: boolean
): TrajectoryRow[] => {
  const runStart = trajectoryRunStart(messages);
  const historyCount = messages.filter((m, i) => isFoldedHistory(m, i, runStart)).length;

  const rows: TrajectoryRow[] = [];
  let historyRowAdded = false;
  let previousGroupId: string | undefined;

  const place = (m: TrajectoryMessage): RowPlacement => {
    const group = spanGroups.get(m.spanId);
    const groupStart = !!group && group.groupId !== previousGroupId;
    previousGroupId = group?.groupId;
    return { spanId: m.spanId, isOutput: m.isOutput, group, groupStart };
  };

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

    if (m.role === "tool_definitions") {
      rows.push({ kind: "tools", key: `tools-${i}`, definitions: normalizeSpanPayload(m.message), ...place(m) });
      i++;
      continue;
    }

    // A segment never crosses the history boundary, so folding hides whole segments.
    const folded = isFoldedHistory(m, i, runStart);
    let end = i + 1;
    while (
      end < messages.length &&
      messages[end].spanId === m.spanId &&
      messages[end].isOutput === m.isOutput &&
      messages[end].role !== "tool_definitions" &&
      isFoldedHistory(messages[end], end, runStart) === folded
    ) {
      end++;
    }
    const slice = messages.slice(i, end);
    const segment = processMessages(slice.map((s) => normalizeSpanPayload(s.message)));
    // Formats can merge or split items, so the view's roles only line up when the counts do.
    const aligned = segment.messages.length === slice.length;
    const placement = place(m);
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
        ...placement,
        groupStart: placement.groupStart && localIndex === 0,
      });
    });
    i = end;
  }
  return rows;
};

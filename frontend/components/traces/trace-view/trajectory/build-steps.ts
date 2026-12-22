import { type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { type TrajectoryPreviewRequest } from "@/lib/traces/trajectory";
import { type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

export type LlmRow = Extract<TrajectoryRow, { type: "llm" }>;
export type ToolRow = Extract<TrajectoryRow, { type: "tool" }>;
export type GroupRow = Extract<TrajectoryRow, { type: "group" }> & {
  /** The call that spawned the subagent; its row heads the subagent instead of its step's tool list. */
  call?: ToolRow;
  block?: BlockSliceInfo;
};

/** A row's place in its block (`buildBlocks`): an LLM call and all it started, which may span several rows. */
export interface BlockSliceInfo {
  key: string;
  starts: boolean;
  ends: boolean;
}

/** One LLM call with the user messages that led to it and the tool calls it made. */
export interface StepRow {
  type: "step";
  key: string;
  users: TrajectoryUserItem[];
  llm?: LlmRow;
  tools: ToolRow[];
  groupId?: string;
  isLast?: boolean;
  block?: BlockSliceInfo;
  /** In an expanded subagent: the subagent's part of its own block. */
  parentBlock?: BlockSliceInfo;
}

export type ViewRow = StepRow | GroupRow;

/** A row drawn inside an expanded subagent, under its card. */
export const isChildRow = (row: ViewRow) => row.type !== "group" && !!row.groupId;

/** The LLM call a step is about; its own row may be missing (a search hid it, or a subagent split its calls). */
export const stepLlmSpanId = (row: StepRow) => row.llm?.item.spanId ?? row.tools[0]?.item.llmSpanId;

const stepSpanIds = (row: StepRow): string[] => [
  ...(row.llm?.span ? [row.llm.item.spanId] : []),
  ...row.tools.flatMap((t) => (t.item.spanId ? [t.item.spanId] : [])),
];

/**
 * Moves the call that spawned a subagent out of its step and onto the subagent's row. The spawning step is the nearest
 * top-level step before it (parallel subagents follow the same step); a step left empty (a search hid the rest) goes.
 */
const withSpawningCall = (group: GroupRow, out: ViewRow[]): GroupRow => {
  const spawner = out.findLast((row): row is StepRow => row.type === "step" && !row.groupId);
  const index = spawner?.tools.findIndex((tool) => tool.item.spanId === group.toolSpanId) ?? -1;
  if (!spawner || index < 0) return group;
  const [call] = spawner.tools.splice(index, 1);
  if (!spawner.llm && spawner.users.length === 0 && spawner.tools.length === 0) out.splice(out.indexOf(spawner), 1);
  return { ...group, call };
};

/**
 * Folds the flat rows into steps: user messages open a step, an LLM output heads it, its tool calls follow it.
 */
export const buildStepRows = (rows: TrajectoryRow[]): ViewRow[] => {
  const out: ViewRow[] = [];
  let current: StepRow | undefined;

  const flush = () => {
    if (current) out.push(current);
    current = undefined;
  };
  const open = (groupId: string | undefined, key: string): StepRow => {
    current = { type: "step", key, users: [], tools: [], groupId };
    return current;
  };

  for (const row of rows) {
    if (row.type === "group") {
      flush();
      out.push(withSpawningCall(row, out));
      continue;
    }
    if (current && current.groupId !== row.groupId) flush();
    switch (row.type) {
      case "user":
        if (current && (current.llm || current.tools.length > 0)) flush();
        (current ?? open(row.groupId, row.key)).users.push(row.item);
        break;
      case "llm":
        if (current && (current.llm || current.tools.length > 0)) flush();
        (current ?? open(row.groupId, row.key)).llm = row;
        break;
      case "tool":
        if (current && (stepLlmSpanId(current) ?? row.item.llmSpanId) !== row.item.llmSpanId) flush();
        (current ?? open(row.groupId, row.key)).tools.push(row);
        break;
    }
  }
  flush();

  // The last step of an expanded subagent closes its part of the card.
  out.forEach((row, i) => {
    if (row.type !== "step" || !row.groupId) return;
    const next = out[i + 1];
    row.isLast = next?.type !== "step" || next.groupId !== row.groupId;
  });

  return out;
};

/** The row a selected span shows in: a step's LLM output or tool call, or the subagent its call spawned. */
export const isRowOfSpan = (row: ViewRow, spanId: string) =>
  row.type === "step" ? stepSpanIds(row).includes(spanId) : row.call?.item.spanId === spanId;

/** The span whose time a step stands for on the timeline. */
export const stepTimeSpanId = (row: StepRow) =>
  row.llm?.item.spanId ?? row.tools[0]?.item.spanId ?? row.tools[0]?.item.llmSpanId ?? row.users[0]?.spanId;

/**
 * The outputs among the given steps to render for their rows. Only structured answers: the pipeline returns prose as it
 * is. Names are the spans' names, which the pipeline keys its cached templates on.
 */
export const previewRequestsOf = (
  rows: ViewRow[],
  nameOf: (spanId: string) => string | undefined
): TrajectoryPreviewRequest[] =>
  rows.flatMap((row) => {
    const llm = row.type === "step" ? row.llm?.item : undefined;
    if (!llm?.isOutput || !llm.text || !/^\s*[[{]/.test(llm.text)) return [];
    return [{ spanId: llm.spanId, name: nameOf(llm.spanId) ?? "" }];
  });

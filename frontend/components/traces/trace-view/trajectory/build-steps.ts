import { type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { type TrajectoryPreviewRequest } from "@/lib/traces/trajectory";
import { type TrajectoryToolItem, type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

type LlmRow = Extract<TrajectoryRow, { type: "llm" }>;
export type ToolRow = Extract<TrajectoryRow, { type: "tool" }>;
export type GroupRow = Extract<TrajectoryRow, { type: "group" }> & {
  /** The call that spawned the subagent; its row heads the subagent instead of its step's tool list. */
  call?: ToolRow;
};

/** One LLM call with the user messages that led to it and the tool calls it made. */
export interface StepRow {
  type: "step";
  key: string;
  users: TrajectoryUserItem[];
  llm?: LlmRow;
  tools: ToolRow[];
  groupId?: string;
  isLast?: boolean;
}

export type ViewRow = StepRow | GroupRow;

export const stepSpanIds = (row: StepRow): string[] => [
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

/** Folds the flat rows into steps: user messages open a step, an LLM output heads it, tool calls follow it. */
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
        (current ?? open(row.groupId, row.key)).tools.push(row);
        break;
    }
  }
  flush();

  // The last step of an expanded subagent closes its card.
  out.forEach((row, i) => {
    if (row.type !== "step" || !row.groupId) return;
    const next = out[i + 1];
    row.isLast = !next || next.type !== "step" || next.groupId !== row.groupId;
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
 * What the given steps still need rendered: each output's text, and each output call without arguments. Grouped by the
 * LLM span; names are the spans' names, which the preview pipeline keys cached templates on.
 */
export const previewRequestsOf = (
  rows: ViewRow[],
  nameOf: (spanId: string) => string | undefined
): TrajectoryPreviewRequest[] => {
  const bySpan = new Map<string, TrajectoryPreviewRequest>();
  const requestFor = (spanId: string) => {
    let request = bySpan.get(spanId);
    if (!request) {
      request = { spanId, name: nameOf(spanId) ?? "", text: false, calls: [] };
      bySpan.set(spanId, request);
    }
    return request;
  };
  const requestCall = (item: TrajectoryToolItem) => {
    if (item.index === undefined || item.input !== undefined) return;
    const name = (item.spanId && nameOf(item.spanId)) || item.name;
    requestFor(item.llmSpanId).calls.push({ key: item.key, index: item.index, name });
  };
  for (const row of rows) {
    if (row.type === "group") {
      if (row.call) requestCall(row.call.item);
      if (row.outputCall) requestCall(row.outputCall);
      continue;
    }
    const llm = row.llm?.item;
    if (llm?.isOutput && llm.text) requestFor(llm.spanId).text = true;
    for (const { item } of row.tools) requestCall(item);
  }
  return [...bySpan.values()];
};

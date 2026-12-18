import { type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { type TrajectoryPreviewRequest } from "@/lib/traces/trajectory";
import { type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

type LlmRow = Extract<TrajectoryRow, { type: "llm" }>;
export type ToolRow = Extract<TrajectoryRow, { type: "tool" }>;
export type GroupRow = Extract<TrajectoryRow, { type: "group" }>;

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
      out.push(row);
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

/** The step a selected span shows in: its LLM output, or the tool call its TOOL span ran. */
export const isRowOfSpan = (row: ViewRow, spanId: string) => row.type === "step" && stepSpanIds(row).includes(spanId);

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
  for (const row of rows) {
    if (row.type !== "step") continue;
    const llm = row.llm?.item;
    if (llm?.isOutput && llm.text) requestFor(llm.spanId).text = true;
    for (const { item } of row.tools) {
      if (item.index === undefined || item.input !== undefined) continue;
      const name = (item.spanId && nameOf(item.spanId)) || item.name;
      requestFor(item.llmSpanId).calls.push({ key: item.key, index: item.index, name });
    }
  }
  return [...bySpan.values()];
};

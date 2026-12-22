import {
  type TraceViewListSpan,
  type TraceViewSpan,
  type TranscriptListGroup,
} from "@/components/traces/trace-view/store/base";
import {
  computeSubagentGroups,
  type CondensedSubagentGroup,
  toLightweight,
} from "@/components/traces/trace-view/store/utils";
import {
  type TrajectoryItem,
  type TrajectoryLlmItem,
  type TrajectoryToolItem,
  type TrajectoryUserItem,
} from "@/lib/traces/trajectory-view";

interface Placement {
  /** Set on the rows of an expanded subagent group. */
  groupId?: string;
}

export type TrajectoryRow =
  | ({ type: "user"; key: string; item: TrajectoryUserItem } & Placement)
  | ({ type: "llm"; key: string; item: TrajectoryLlmItem; span?: TraceViewListSpan } & Placement)
  | ({ type: "tool"; key: string; item: TrajectoryToolItem; span?: TraceViewListSpan } & Placement)
  | {
      type: "group";
      key: string;
      group: TranscriptListGroup;
      /** The TOOL span of the call that spawned the subagent. */
      toolSpanId: string;
      spanIds: Set<string>;
      /** Of its system prompt, which names it when its call has no description. */
      promptHash?: string;
      /** The subagent's first user message and its result, for the collapsed card. */
      input: string | null;
      output: string | null;
      /** The result as a call, when the subagent's last LLM call wrote no text (a hand-back tool carries the report). */
      outputCall?: TrajectoryToolItem;
    };

/** The span a row belongs to: a tool call belongs to the LLM call that made it. */
const ownerSpanId = (item: TrajectoryItem) => (item.kind === "tool" ? item.llmSpanId : item.spanId);

const itemSpanIds = (item: TrajectoryItem) =>
  item.kind === "tool" && item.spanId ? [item.llmSpanId, item.spanId] : [ownerSpanId(item)];

const lightweight = new WeakMap<TraceViewSpan, TraceViewListSpan>();
const lightweightOf = (span: TraceViewSpan | undefined) => {
  if (!span) return undefined;
  let light = lightweight.get(span);
  if (!light) lightweight.set(span, (light = toLightweight(span)));
  return light;
};

const isLlm = (span: TraceViewSpan) => span.spanType === "LLM" || span.spanType === "CACHED";

const rowOf = (item: TrajectoryItem, spansById: Map<string, TraceViewSpan>, placement: Placement): TrajectoryRow => {
  switch (item.kind) {
    case "user":
      return { type: "user", key: item.key, item, ...placement };
    case "llm":
      return {
        type: "llm",
        key: item.key,
        item,
        span: item.isOutput ? lightweightOf(spansById.get(item.spanId)) : undefined,
        ...placement,
      };
    case "tool":
      return {
        type: "tool",
        key: item.key,
        item,
        span: item.spanId ? lightweightOf(spansById.get(item.spanId)) : undefined,
        ...placement,
      };
  }
};

const groupRow = (
  group: CondensedSubagentGroup,
  items: TrajectoryItem[],
  spansById: Map<string, TraceViewSpan>
): TrajectoryRow => {
  const spans = group.spanIds.flatMap((id) => {
    const span = spansById.get(id);
    return span && span.spanType !== "DEFAULT" ? [span] : [];
  });
  const llms = spans.filter(isLlm);
  const toolSpan = spansById.get(group.toolSpanId);
  const firstLlmSpanId = llms[0]?.spanId ?? null;
  const lastLlmSpanId = llms.at(-1)?.spanId ?? null;
  const last = items.findLast((item): item is TrajectoryLlmItem => item.kind === "llm" && item.isOutput);
  const outputCall =
    last && !last.text
      ? items.findLast((item): item is TrajectoryToolItem => item.kind === "tool" && item.llmSpanId === last.spanId)
      : undefined;

  return {
    type: "group",
    key: group.groupId,
    toolSpanId: group.toolSpanId,
    spanIds: new Set(group.spanIds),
    promptHash: llms[0]?.attributes?.["lmnr.span.prompt_hash"],
    input: items.find((item) => item.kind === "user")?.text ?? null,
    output: last?.text || null,
    outputCall,
    group: {
      type: "group",
      groupId: group.groupId,
      name: toolSpan?.name ?? spans[0]?.name ?? "Subagent",
      firstSpan: lightweightOf(spans[0] ?? toolSpan)!,
      firstLlmSpanId,
      lastLlmSpanId: lastLlmSpanId !== firstLlmSpanId ? lastLlmSpanId : null,
      startTime: spans[0]?.startTime ?? toolSpan?.startTime ?? "",
      endTime: spans.reduce((end, s) => (s.endTime > end ? s.endTime : end), spans[0]?.endTime ?? ""),
      inputTokens: spans.reduce((sum, s) => sum + s.inputTokens, 0),
      outputTokens: spans.reduce((sum, s) => sum + s.outputTokens, 0),
      cacheReadInputTokens: spans.reduce((sum, s) => sum + (s.cacheReadInputTokens ?? 0), 0),
      totalCost: spans.reduce((sum, s) => sum + s.totalCost, 0),
    },
  };
};

/**
 * The trajectory's rows for the spans on screen. A row stays while one of its spans is in the store (a search narrows
 * them) and in the timeline selection. Rows of a subagent (`computeSubagentGroups`, as in the transcript) fold into one
 * card, expanded per `expandedGroups`: right after the call that spawned it, else at the position of its first row.
 */
export const buildTrajectoryRows = (
  items: TrajectoryItem[],
  spans: TraceViewSpan[],
  visibleSpanIds: Set<string>,
  expandedGroups: Set<string>
): TrajectoryRow[] => {
  const spansById = new Map(spans.map((span) => [span.spanId, span]));
  const shown = (id: string) => spansById.has(id) && (visibleSpanIds.size === 0 || visibleSpanIds.has(id));
  const kept = items.filter((item) => itemSpanIds(item).some(shown));

  const groups = computeSubagentGroups(spans);
  const groupOf = new Map<string, CondensedSubagentGroup>();
  for (const group of groups) {
    for (const id of group.spanIds) groupOf.set(id, group);
  }
  const members = new Map<string, TrajectoryItem[]>();
  for (const item of kept) {
    const group = groupOf.get(ownerSpanId(item));
    if (!group) continue;
    const list = members.get(group.groupId);
    if (list) list.push(item);
    else members.set(group.groupId, [item]);
  }
  // A subagent's card follows the call that spawned it, when that call is on screen.
  const spawned = new Map(groups.map((group) => [group.toolSpanId, group]));
  const anchored = new Set(
    kept.flatMap((item) => (item.kind === "tool" && item.spanId && spawned.get(item.spanId)?.groupId) || [])
  );

  const rows: TrajectoryRow[] = [];
  const emitGroup = (group: CondensedSubagentGroup) => {
    const children = members.get(group.groupId);
    if (!children) return;
    rows.push(groupRow(group, children, spansById));
    if (!expandedGroups.has(group.groupId)) return;
    for (const child of children) rows.push(rowOf(child, spansById, { groupId: group.groupId }));
  };

  const emitted = new Set<string>();
  for (const item of kept) {
    const group = groupOf.get(ownerSpanId(item));
    if (!group) {
      rows.push(rowOf(item, spansById, {}));
      const spawn = item.kind === "tool" && item.spanId ? spawned.get(item.spanId) : undefined;
      if (spawn) emitGroup(spawn);
    } else if (!anchored.has(group.groupId) && !emitted.has(group.groupId)) {
      emitted.add(group.groupId);
      emitGroup(group);
    }
  }
  return rows;
};

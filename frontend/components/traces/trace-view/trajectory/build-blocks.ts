import { stepLlmSpanId, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";

/**
 * Groups rows into blocks: one LLM call, with the user messages before it and the tool calls and subagents it started.
 * A subagent puts the calls after it on a row of their own, and its steps, when expanded, are blocks inside the block.
 */
export const buildBlocks = (rows: ViewRow[]): ViewRow[] => {
  const openBlocks = new Map<string | undefined, { key: string; llmSpanId?: string }>();
  const keys = rows.map((row) => {
    // A subagent's row belongs to its parent's block.
    const scope = row.type === "group" ? undefined : row.groupId;
    const llmSpanId = row.type === "group" ? row.call?.item.llmSpanId : stepLlmSpanId(row);
    const open = openBlocks.get(scope);
    const goesOn =
      !!open &&
      (row.type === "group"
        ? !llmSpanId || llmSpanId === open.llmSpanId
        : !row.llm && row.users.length === 0 && llmSpanId === open.llmSpanId);
    const block = goesOn ? open : { key: row.key, llmSpanId };
    openBlocks.set(scope, block);
    return block.key;
  });
  const lastRowOf = new Map(keys.map((key, i) => [key, i]));
  const subagentBlocks = new Map<string, ViewRow["block"]>();
  return rows.map((row, i) => {
    // A block is keyed by its first row.
    const block = { key: keys[i], starts: keys[i] === row.key, ends: lastRowOf.get(keys[i]) === i };
    if (row.type === "step") return { ...row, block, parentBlock: subagentBlocks.get(row.groupId ?? "") };
    subagentBlocks.set(row.group.groupId, block);
    return { ...row, block };
  });
};

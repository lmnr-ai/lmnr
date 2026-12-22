import { memo } from "react";
import { shallow } from "zustand/shallow";

import { type StepRow } from "@/components/traces/trace-view/trajectory/build-steps";
import BlockSlice from "@/components/traces/trace-view/trajectory/step/block-slice";
import LlmRowView from "@/components/traces/trace-view/trajectory/step/llm-row";
import ToolStep from "@/components/traces/trace-view/trajectory/step/tool-step";
import UserMessage from "@/components/traces/trace-view/trajectory/step/user-message";
import SubagentFrame from "@/components/traces/trace-view/trajectory/subagent/frame";
import { type OpenMessage } from "@/components/traces/trace-view/trajectory/use-open-message";
import { cn } from "@/lib/utils";

interface StepProps {
  row: StepRow;
  /** The selected span when it is one of this step's, else undefined. */
  selectedSpanId?: string;
  /** The selected span is in this step's block, maybe in another row of it. */
  blockSelected: boolean;
  onOpenMessage: OpenMessage;
}

/** One step of the conversation: user turns as bubbles on the right, the LLM call's output, then each tool call. */
function Step({ row, selectedSpanId, blockSelected, onOpenMessage }: StepProps) {
  const { llm, tools, users, block } = row;
  // An earlier turn this trace only received as input opens in the span that received it.
  const openCall = () =>
    llm && onOpenMessage(llm.item.spanId, llm.item.position, llm.item.isOutput ? "output" : "input");

  const content = (
    // In a subagent, the card keeps clear of the guide line on its left and of its parent card's edge on its right.
    <div className={cn("relative flex flex-col gap-2", row.groupId ? "pl-1.5 pr-2.5" : "px-1")}>
      {block?.starts && <div className="h-2" />}
      {users.map((user) => (
        <UserMessage key={user.key} user={user} onClick={() => onOpenMessage(user.spanId, user.position)} />
      ))}
      {(llm || tools.length > 0) && (
        <BlockSlice slice={block} selected={blockSelected} inSubagent={!!row.groupId}>
          {llm && <LlmRowView llm={llm} onOpen={openCall} />}
          {tools.map((tool) => (
            <ToolStep key={tool.key} tool={tool} selected={!!selectedSpanId && tool.item.spanId === selectedSpanId} />
          ))}
        </BlockSlice>
      )}
    </div>
  );
  return row.groupId ? <SubagentFrame isLast={row.isLast}>{content}</SubagentFrame> : content;
}

const isSameRow = (a: { item: object; span?: object }, b?: { item: object; span?: object }) =>
  a.item === b?.item && a.span === b.span;

/** Every fold, unfold and loaded preview rebuilds the rows; a step whose contents are the same is not drawn again. */
const isSameStep = (a: StepRow, b: StepRow) =>
  a.key === b.key &&
  a.groupId === b.groupId &&
  a.isLast === b.isLast &&
  shallow(a.block, b.block) &&
  shallow(a.users, b.users) &&
  (a.llm ? isSameRow(a.llm, b.llm) : !b.llm) &&
  a.tools.length === b.tools.length &&
  a.tools.every((tool, i) => isSameRow(tool, b.tools[i]));

export default memo(
  Step,
  ({ row, ...rest }, { row: nextRow, ...nextRest }) => isSameStep(row, nextRow) && shallow(rest, nextRest)
);

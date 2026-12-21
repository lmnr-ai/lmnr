import { memo } from "react";

import SpanTypeIcon from "@/components/traces/span-type-icon";
import { type StepRow } from "@/components/traces/trace-view/trajectory/build-steps";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import StepOutput from "@/components/traces/trace-view/trajectory/step/step-output";
import ToolCall from "@/components/traces/trace-view/trajectory/step/tool-call";
import SubagentFrame from "@/components/traces/trace-view/trajectory/subagent/frame";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { getSpanDisplayName } from "@/components/traces/trace-view/utils";
import { SpanType } from "@/lib/traces/types";
import { cn } from "@/lib/utils";

interface StepProps {
  row: StepRow;
  /** The selected span when it is one of this step's, else undefined. */
  selectedSpanId?: string;
  onSelectSpanId: (spanId: string) => void;
  /** Opens an input message (a user or earlier assistant turn) in the span that received it. */
  onOpenMessage: (spanId: string, position?: number) => void;
}

/** One step of the conversation: user turns as bubbles on the right, then the LLM call's output and its tool calls. */
function Step({ row, selectedSpanId, onSelectSpanId, onOpenMessage }: StepProps) {
  const { llm } = row;
  const llmSelected = !!llm && selectedSpanId === llm.item.spanId;

  const content = (
    <div className="flex flex-col gap-3 px-2.5 pt-3">
      {row.users.map((user) => (
        <div key={user.key} className="flex justify-end pl-12">
          <div
            onClick={() => onOpenMessage(user.spanId, user.position)}
            className="max-w-full cursor-pointer rounded-2xl rounded-br-sm bg-muted px-3.5 py-2 transition-colors hover:bg-muted/70 light:bg-surface-down-2 light:hover:bg-surface-down-3"
          >
            <CollapsedTextWithMore text={user.text} lineHeight={17} maxLines={4} className="light:text-foreground" />
          </div>
        </div>
      ))}
      {(llm || row.tools.length > 0) && (
        <div className="flex flex-col gap-1.5">
          {llm && (
            <div
              // An earlier turn this trace received as input opens in the span that received it.
              onClick={() =>
                llm.span ? onSelectSpanId(llm.item.spanId) : onOpenMessage(llm.item.spanId, llm.item.position)
              }
              className={cn(
                "-mx-1.5 flex cursor-pointer gap-2.5 rounded-md px-1.5 pb-1.5 pt-1 transition-colors hover:bg-emphasis-1",
                llmSelected && "bg-primary/5 hover:bg-primary/10"
              )}
            >
              <SpanTypeIcon
                spanType={SpanType.LLM}
                status={llm.span?.status}
                containerWidth={20}
                containerHeight={20}
                size={12}
                className="rounded-md"
              />
              <div className="flex min-w-0 flex-1 flex-col gap-1">
                <div className="flex h-5 min-w-0 items-center gap-2">
                  <span className="truncate text-[13px] font-medium text-foreground">
                    {llm.span ? getSpanDisplayName(llm.span) : "Assistant"}
                  </span>
                  <div className="ml-auto shrink-0 text-muted-foreground">
                    <SpanStats span={llm.span} />
                  </div>
                </div>
                <StepOutput item={llm.item} />
              </div>
            </div>
          )}
          {row.tools.length > 0 && (
            // Under the text column: icon and gap (30px), less the tool row's own padding.
            <div className="-mr-1.5 ml-6 flex flex-col gap-1">
              {row.tools.map((tool) => (
                <ToolCall
                  key={tool.key}
                  tool={tool}
                  selected={!!tool.item.spanId && selectedSpanId === tool.item.spanId}
                  onSelect={() => onSelectSpanId(tool.item.spanId ?? tool.item.llmSpanId)}
                />
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
  return row.groupId ? <SubagentFrame isLast={row.isLast}>{content}</SubagentFrame> : content;
}

export default memo(Step);

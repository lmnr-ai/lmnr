import { useRef } from "react";

import { type LlmRow } from "@/components/traces/trace-view/trajectory/build-steps";
import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import ThinkingRow from "@/components/traces/trace-view/trajectory/step/thinking-row";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { getSpanDisplayName } from "@/components/traces/trace-view/utils";
import { cn } from "@/lib/utils";

// Not a lone `[`: prose may start with a markdown link.
const JSON_START = /^\s*(\{|\[\s*[[{"])/;

interface LlmRowViewProps {
  llm: LlmRow;
  /** Opens the call in the span panel. */
  onOpen: () => void;
}

/** An LLM call: a line with its model and numbers, which opens it, then its thinking and what it wrote. */
export default function LlmRowView({ llm: { item, span }, onOpen }: LlmRowViewProps) {
  const [open, toggle] = useOpenRow(item.key);
  const responseRef = useRef<HTMLDivElement>(null);
  return (
    <>
      <div
        onClick={onOpen}
        className="flex min-w-0 cursor-pointer items-center gap-2 bg-foreground/[0.04] px-3 py-1.5 transition-colors hover:bg-foreground/[0.07]"
      >
        <span
          className={cn(
            "min-w-0 truncate text-xs",
            span?.status === "error" ? "text-destructive-text" : "text-purple-text"
          )}
        >
          {span ? getSpanDisplayName(span) : "Assistant"}
        </span>
        <div className="ml-auto shrink-0">
          <SpanStats span={span} />
        </div>
      </div>
      {item.reasoning && <ThinkingRow item={item} reasoning={item.reasoning} />}
      {item.text && (
        <div ref={responseRef} className="border-t px-3 py-2">
          <CollapsedTextWithMore
            text={item.text}
            plain={JSON_START.test(item.text)}
            expanded={open}
            onToggle={toggle}
            rowRef={responseRef}
            lineHeight={17}
            className="text-foreground"
            fullText={
              item.isPartial && (
                <FullText
                  spanId={item.spanId}
                  position={item.isOutput ? undefined : item.position}
                  part="text"
                  start={item.text}
                />
              )
            }
          />
        </div>
      )}
    </>
  );
}

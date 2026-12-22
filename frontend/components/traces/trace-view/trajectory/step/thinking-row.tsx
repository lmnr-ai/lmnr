import { Lightbulb } from "lucide-react";
import { useRef } from "react";

import { plainText } from "@/components/traces/trace-view/trajectory/plain-text";
import DisclosureRow from "@/components/traces/trace-view/trajectory/step/disclosure-row";
import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import { isLong } from "@/components/traces/trace-view/trajectory/step/is-long";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import Markdown from "@/components/traces/trace-view/transcript/markdown";
import ShowMoreButton from "@/components/traces/trace-view/transcript/show-more-button";
import { type TrajectoryLlmItem } from "@/lib/traces/trajectory-view";

interface ThinkingRowProps {
  item: TrajectoryLlmItem;
  reasoning: string;
}

/** What the model thought before it answered or made its calls, marked by its icon: one line, in full once opened. */
export default function ThinkingRow({ item, reasoning }: ThinkingRowProps) {
  const [open, toggle] = useOpenRow(`thinking-${item.key}`);
  const titleRef = useRef<HTMLDivElement>(null);
  return (
    <DisclosureRow
      icon={
        <span className="flex size-5 items-center justify-center text-muted-foreground">
          <Lightbulb size={14} />
        </span>
      }
      label="thinking"
      open={open}
      onToggle={toggle}
      titleRef={titleRef}
      // Once open, the text itself starts beside the icon.
      title={
        !open && (
          <span className="min-w-0 truncate text-[13px] text-secondary-foreground/95">{plainText(reasoning)}</span>
        )
      }
    >
      {open && (
        <div className="text-[13px] text-secondary-foreground/95">
          {item.isReasoningPartial ? (
            <FullText
              spanId={item.spanId}
              position={item.isOutput ? undefined : item.position}
              part="reasoning"
              start={reasoning}
            />
          ) : (
            <Markdown output={reasoning} className="text-inherit [&_*]:!text-[13px]" contentClassName="pb-0" />
          )}
          {isLong(reasoning, "thinking") && <ShowMoreButton expanded foldedRef={titleRef} onToggle={toggle} />}
        </div>
      )}
    </DisclosureRow>
  );
}

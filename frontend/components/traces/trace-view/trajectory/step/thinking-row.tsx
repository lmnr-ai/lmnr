import { Lightbulb } from "lucide-react";

import DisclosureRow from "@/components/traces/trace-view/trajectory/step/disclosure-row";
import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import ShowLess from "@/components/traces/trace-view/trajectory/step/show-less";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import Markdown from "@/components/traces/trace-view/transcript/markdown";
import { type TrajectoryLlmItem } from "@/lib/traces/trajectory-view";

interface ThinkingRowProps {
  item: TrajectoryLlmItem;
  reasoning: string;
}

/** What the model thought before it answered or made its calls, marked by its icon: a few lines, all once opened. */
export default function ThinkingRow({ item, reasoning }: ThinkingRowProps) {
  const [open, toggle] = useOpenRow(`thinking-${item.key}`);
  return (
    <DisclosureRow
      icon={
        <span className="flex w-4 items-center justify-center text-muted-foreground">
          <Lightbulb size={14} />
        </span>
      }
      label="thinking"
      open={open}
      onToggle={toggle}
      // The text itself starts beside the icon.
      title={null}
    >
      <div className="text-[13px] text-secondary-foreground/95">
        {open && item.isReasoningPartial ? (
          <FullText
            spanId={item.spanId}
            position={item.isOutput ? undefined : item.position}
            part="reasoning"
            start={reasoning}
          />
        ) : (
          // The cap is for tables, which line-clamp does not count. Links work once open: folded, a click would do both.
          <div className={open ? undefined : "pointer-events-none line-clamp-4 max-h-32"}>
            <Markdown output={reasoning} className="text-inherit [&_*]:!text-[13px]" contentClassName="pb-0" />
          </div>
        )}
        {open && <ShowLess onClose={toggle} />}
      </div>
    </DisclosureRow>
  );
}

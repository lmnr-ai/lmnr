import { Coins } from "lucide-react";
import { memo, useRef } from "react";

import { type ToolRow } from "@/components/traces/trace-view/trajectory/build-steps";
import DisclosureRow from "@/components/traces/trace-view/trajectory/step/disclosure-row";
import RowTitle from "@/components/traces/trace-view/trajectory/step/row-title";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import ToolDetails from "@/components/traces/trace-view/trajectory/step/tool-details";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import { formatTokensCompact } from "@/lib/traces/format";
import { cn } from "@/lib/utils";

interface ToolStepProps {
  tool: ToolRow;
  /** Its TOOL span is selected. */
  selected: boolean;
}

/** A tool call: its name and arguments on one line, and once opened, all of its input and output. */
function ToolStep({ tool: { item, span }, selected }: ToolStepProps) {
  const [open, toggle] = useOpenRow(`output-${item.key}`);
  const rowRef = useRef<HTMLDivElement>(null);
  return (
    <DisclosureRow
      label="output"
      open={open}
      onToggle={toggle}
      selected={selected}
      rowRef={rowRef}
      title={
        <>
          <RowTitle className={cn("shrink-0", span?.status === "error" ? "text-destructive-text" : "text-tool")}>
            {item.name}
          </RowTitle>
          {!open && <span className="min-w-0 truncate text-[13px] text-muted-foreground">{item.input}</span>}
        </>
      }
      stats={
        <>
          {/* About 4 characters per token. */}
          {!!item.outputLength && (
            <span
              className="inline-flex items-center gap-1 whitespace-nowrap text-xs"
              title="Output size in tokens, estimated"
            >
              <Coins size={12} className="size-3 min-h-3 min-w-3" />
              {formatTokensCompact(Math.ceil(item.outputLength / 4))}
            </span>
          )}
          <SpanStats span={span} />
        </>
      }
    >
      {open && <ToolDetails item={item} rowRef={rowRef} onClose={toggle} />}
    </DisclosureRow>
  );
}

export default memo(ToolStep);

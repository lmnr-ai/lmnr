import { Coins } from "lucide-react";
import { memo, useRef } from "react";

import { type ToolRow } from "@/components/traces/trace-view/trajectory/build-steps";
import DisclosureRow from "@/components/traces/trace-view/trajectory/step/disclosure-row";
import RowIcon from "@/components/traces/trace-view/trajectory/step/row-icon";
import RowTitle from "@/components/traces/trace-view/trajectory/step/row-title";
import SpanStats from "@/components/traces/trace-view/trajectory/step/span-stats";
import ToolDetails from "@/components/traces/trace-view/trajectory/step/tool-details";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import { getSpanDisplayName } from "@/components/traces/trace-view/utils";
import { formatTokensCompact } from "@/lib/traces/format";
import { SpanType } from "@/lib/traces/types";

interface ToolStepProps {
  tool: ToolRow;
  /** Its TOOL span is selected. */
  selected: boolean;
}

/** A tool call: its name and arguments on one line, and once opened, all of its input and output. */
function ToolStep({ tool: { item, span }, selected }: ToolStepProps) {
  const [open, toggle] = useOpenRow(`output-${item.key}`);
  const titleRef = useRef<HTMLDivElement>(null);
  return (
    <DisclosureRow
      icon={<RowIcon type={SpanType.TOOL} status={span?.status} />}
      label="output"
      open={open}
      onToggle={toggle}
      selected={selected}
      titleRef={titleRef}
      title={
        <>
          <RowTitle className="shrink-0">{span ? getSpanDisplayName(span) : item.name}</RowTitle>
          <span className="min-w-0 truncate text-[13px] text-muted-foreground">{item.description ?? item.input}</span>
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
      {open && <ToolDetails item={item} titleRef={titleRef} onClose={toggle} />}
    </DisclosureRow>
  );
}

export default memo(ToolStep);

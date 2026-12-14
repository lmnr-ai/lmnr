import { memo } from "react";

import SpanTypeIcon from "@/components/traces/span-type-icon";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { type TrajectoryStepDetails } from "@/lib/traces/trajectory";
import { SpanType } from "@/lib/traces/types";

/**
 * Under an LLM row: its thinking when it wrote no text, and the tool calls no TOOL span ran. A call that a TOOL span
 * ran is that span's own row.
 */
const StepDetails = ({ details }: { details: TrajectoryStepDetails }) => (
  <div className="flex flex-col gap-1 pl-7">
    {details.reasoning && (
      <CollapsedTextWithMore text={details.reasoning} lineHeight={17} maxLines={3} className="opacity-70" />
    )}
    {details.toolCalls.map((call, i) => (
      <div key={i} className="flex min-w-0 items-center gap-1.5 text-xs">
        <SpanTypeIcon
          spanType={SpanType.TOOL}
          containerWidth={16}
          containerHeight={16}
          size={11}
          className="shrink-0"
        />
        <span className="shrink-0 font-medium text-secondary-foreground">{call.name}</span>
        <span className="min-w-0 truncate font-mono text-muted-foreground">{call.args}</span>
      </div>
    ))}
  </div>
);

export default memo(StepDetails);

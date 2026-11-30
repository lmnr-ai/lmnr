import JsonTooltip from "@/components/ui/json-tooltip";
import { agentInputText } from "@/lib/traces/agent-input";
import { SpanType } from "@/lib/traces/types";
import { SPAN_TYPE_TO_COLOR } from "@/lib/traces/utils";

/** The trace's agent input, as the session view shows it, clamped to two lines behind a root-span-colored rule. */
export default function InputCell({ agentInput, spanType }: { agentInput?: string; spanType?: SpanType }) {
  const text = agentInputText(agentInput);
  if (!text) return <span className="text-foreground-300">-</span>;

  return (
    <JsonTooltip data={agentInput}>
      <div
        className="line-clamp-2 border-l-2 pl-2 text-xs whitespace-normal break-words text-foreground-100"
        style={{
          borderLeftColor: SPAN_TYPE_TO_COLOR[spanType ?? SpanType.DEFAULT] ?? SPAN_TYPE_TO_COLOR[SpanType.DEFAULT],
        }}
      >
        {text}
      </div>
    </JsonTooltip>
  );
}

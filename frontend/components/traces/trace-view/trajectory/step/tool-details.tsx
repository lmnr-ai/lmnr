import { isPlainObject } from "lodash";
import { type ReactNode, type RefObject } from "react";

import { isLong } from "@/components/traces/trace-view/trajectory/step/is-long";
import JsonText from "@/components/traces/trace-view/trajectory/step/json-text";
import { useMessageContent, useToolOutput } from "@/components/traces/trace-view/trajectory/use-opened-content";
import ShowMoreButton from "@/components/traces/trace-view/transcript/show-more-button";
import { Skeleton } from "@/components/ui/skeleton";
import { formatTokensCompact } from "@/lib/traces/format";
import { type TrajectoryToolItem } from "@/lib/traces/trajectory-view";

interface ToolDetailsProps {
  item: TrajectoryToolItem;
  /** The call's title line, which takes the button's place when its details fold. */
  titleRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}

const valueText = (value: unknown) => (typeof value === "string" ? value : (JSON.stringify(value, null, 2) ?? ""));

interface SectionProps {
  label: string;
  note?: string;
  children: ReactNode;
}

/** The input or the output of an opened call, under a title of its own. */
const Section = ({ label, note, children }: SectionProps) => (
  <div className="border-t first:border-t-0">
    <div className="flex items-center justify-between border-b bg-foreground/[0.04] px-3 py-1 text-xs">
      <span className="font-medium text-foreground">{label}</span>
      {note && <span className="tabular-nums text-muted-foreground">{note}</span>}
    </div>
    <div className="whitespace-pre-wrap break-words px-3 py-2 font-mono text-xs leading-[21px] text-secondary-foreground/95">
      {children}
    </div>
  </div>
);

/** The arguments by name, strings as written: a command or a file keeps its line breaks. */
const Arguments = ({ args }: { args: unknown }) => {
  if (!isPlainObject(args)) return valueText(args);
  return Object.entries(args as Record<string, unknown>).map(([name, value]) => {
    const text = valueText(value);
    return (
      <div key={name}>
        <span className="text-primary-text">{name}:</span>
        {text.includes("\n") ? "\n" : " "}
        {typeof value === "string" ? text : <JsonText text={text} />}
      </div>
    );
  });
};

/** An opened call: all its arguments, and its whole output. */
export default function ToolDetails({ item, titleRef, onClose }: ToolDetailsProps) {
  const message = useMessageContent(item.llmSpanId);
  const { data, error, isLoading } = useToolOutput(item);
  const output = data?.output;
  const loaded = item.index === undefined ? undefined : message.data?.calls[item.index];
  // Until the arguments load, or for a call this trace only received, the start of them.
  const args = loaded ?? item.input;
  const isEmpty = isPlainObject(args) && Object.keys(args as object).length === 0;
  return (
    <div className="mb-1">
      {/* Darker than whatever card it sits in, in both themes, so it reads as pressed in. */}
      <div className="overflow-clip rounded-md border bg-black/25 light:bg-foreground/[0.05]">
        {args && !isEmpty ? (
          <Section label="Input">
            <Arguments args={args} />
          </Section>
        ) : null}
        <Section
          label="Output"
          // About 4 characters per token.
          note={item.outputLength ? `~${formatTokensCompact(Math.ceil(item.outputLength / 4))} tokens` : undefined}
        >
          {isLoading ? (
            <Skeleton className="my-1 h-3 w-60 max-w-[60%]" />
          ) : (
            (output && <JsonText text={output} />) || (
              <span className="text-muted-foreground">{error ? "Could not load the output." : "No output."}</span>
            )
          )}
        </Section>
      </div>
      {(isLong(output ?? "", "tool") || isLong(valueText(args), "tool")) && (
        <ShowMoreButton expanded foldedRef={titleRef} onToggle={onClose} />
      )}
    </div>
  );
}

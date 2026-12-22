import { isPlainObject } from "lodash";
import { type ReactNode } from "react";

import JsonText from "@/components/traces/trace-view/trajectory/step/json-text";
import ShowLess from "@/components/traces/trace-view/trajectory/step/show-less";
import { useMessageContent, useToolOutput } from "@/components/traces/trace-view/trajectory/use-opened-content";
import { Skeleton } from "@/components/ui/skeleton";
import { formatTokensCompact } from "@/lib/traces/format";
import { type TrajectoryToolItem } from "@/lib/traces/trajectory-view";

interface ToolDetailsProps {
  item: TrajectoryToolItem;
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
export default function ToolDetails({ item, onClose }: ToolDetailsProps) {
  const message = useMessageContent(item.llmSpanId);
  const result = useToolOutput(item);
  const output = result.data?.output;
  const loaded = item.index === undefined ? undefined : message.data?.calls[item.index];
  // For a call this trace only received, the start of them.
  const args = loaded ?? item.input;
  const isEmpty = isPlainObject(args) && Object.keys(args as object).length === 0;
  // Both at once: the details come in finished. The placeholder is for a slow load only. Keyed apart, or the details
  // would take over its element, and with it a fade that has already run.
  if (message.isLoading || result.isLoading) {
    return (
      <div key="loading" className="animate-in fade-in fill-mode-backwards delay-200">
        <Skeleton className="my-1 h-3 w-60 max-w-[60%]" />
      </div>
    );
  }
  return (
    // From under the arrow, not the tool's name: as far from the card on the left as on the right.
    <div key="details" className="mb-1 -ml-4.5 animate-in fade-in duration-300">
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
          {output ? (
            <JsonText text={output} />
          ) : (
            <span className="text-muted-foreground">{result.error ? "Could not load the output." : "No output."}</span>
          )}
        </Section>
      </div>
      <ShowLess onClose={onClose} />
    </div>
  );
}

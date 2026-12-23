import { useMessageContent } from "@/components/traces/trace-view/trajectory/use-opened-content";
import Markdown from "@/components/traces/trace-view/transcript/markdown";
import { resolveContentMode } from "@/lib/spans/resolve-content-mode";

interface FullTextProps {
  spanId: string;
  /** An input message's index; without it, the span's output. */
  position?: number;
  part: "text" | "reasoning";
  /** What the row has of it, shown until the rest loads. */
  start: string;
}

/** A message's whole text or thinking: prose as markdown, a structured answer as JSON. */
export default function FullText({ spanId, position, part, start }: FullTextProps) {
  const { data, error } = useMessageContent(spanId, position);
  const text = data?.[part] || start;
  const { mode, value } = resolveContentMode(text);
  return (
    <>
      {mode === "json" ? (
        <pre className="whitespace-pre-wrap break-words font-mono text-xs leading-[21px]">{value}</pre>
      ) : (
        <Markdown output={text} className="text-inherit [&_*]:!text-[13px]" contentClassName="pb-0" />
      )}
      {error && <p className="text-xs text-muted-foreground">Could not load the rest of this message.</p>}
    </>
  );
}

import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { Skeleton } from "@/components/ui/skeleton";

/** A folded subagent's input or result; `undefined` while it loads with the previews. */
export default function LabeledText({ label, text }: { label: string; text: string | null | undefined }) {
  if (text === null || text === "") return null;
  return (
    <div className="flex min-w-0 gap-2 pl-[21px]">
      <span className="w-6 shrink-0 pt-px text-xs text-muted-foreground">{label}</span>
      {text === undefined ? (
        <Skeleton className="mt-0.5 h-3 w-40 max-w-[40%]" />
      ) : (
        <CollapsedTextWithMore text={text} lineHeight={17} maxLines={2} className="min-w-0 flex-1" />
      )}
    </div>
  );
}

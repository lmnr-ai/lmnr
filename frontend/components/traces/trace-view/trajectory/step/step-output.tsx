import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { type TrajectoryLlmItem } from "@/lib/traces/trajectory-view";

// One step lighter than muted in light mode, where muted reads close to body text.
const THINKING_TEXT = "text-muted-foreground light:text-foreground-500";

/** What the model wrote, or its thinking, under a quote bar, when it wrote nothing. */
export default function StepOutput({ item }: { item: TrajectoryLlmItem }) {
  if (item.text) return <CollapsedTextWithMore text={item.text} lineHeight={17} />;
  if (!item.reasoning) return null;
  return (
    <div className="border-l-2 border-foreground/15 pl-2.5">
      <CollapsedTextWithMore text={item.reasoning} lineHeight={17} maxLines={2} className={THINKING_TEXT} />
    </div>
  );
}

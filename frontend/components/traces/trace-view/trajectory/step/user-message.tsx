import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

/** What was sent to the agent, as a bubble on the right; the agent's own steps are on the left. */
export default function UserMessage({ user, onClick }: { user: TrajectoryUserItem; onClick: () => void }) {
  return (
    <div className="flex justify-end pl-12 pr-1.5">
      <div
        onClick={onClick}
        className="max-w-full cursor-pointer rounded-2xl rounded-br-sm bg-muted px-3.5 py-2 transition-colors hover:bg-muted/70 light:bg-surface-down-2 light:hover:bg-surface-down-3"
      >
        <CollapsedTextWithMore
          text={user.text}
          keptKey={user.key}
          lineHeight={17}
          maxLines={4}
          fullText={
            user.isPartial && <FullText spanId={user.spanId} position={user.position} part="text" start={user.text} />
          }
          className="light:text-foreground"
        />
      </div>
    </div>
  );
}

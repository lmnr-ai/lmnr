import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

/** What was sent to the agent, as a bubble on the right; the agent's own steps are on the left. */
export default function UserMessage({ user, onClick }: { user: TrajectoryUserItem; onClick: () => void }) {
  const [open, toggle] = useOpenRow(user.key);
  return (
    <div className="flex justify-end pl-12">
      <div
        data-fold-row
        onClick={onClick}
        className="max-w-full cursor-pointer rounded-lg bg-blue-text/20 px-3.5 py-2 transition-colors hover:bg-blue-text/25 light:bg-blue-text/12 light:hover:bg-blue-text/18"
      >
        <div className="mb-0.5 text-xs font-medium text-blue-text">User</div>
        <CollapsedTextWithMore
          text={user.text}
          expanded={open}
          onToggle={toggle}
          lineHeight={17}
          fullText={
            user.isPartial && <FullText spanId={user.spanId} position={user.position} part="text" start={user.text} />
          }
          className="text-foreground"
        />
      </div>
    </div>
  );
}

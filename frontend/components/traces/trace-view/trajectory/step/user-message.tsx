import FullText from "@/components/traces/trace-view/trajectory/step/full-text";
import { useOpenRow } from "@/components/traces/trace-view/trajectory/use-open-row";
import { messagePath, useLoadOnHover } from "@/components/traces/trace-view/trajectory/use-opened-content";
import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { type TrajectoryUserItem } from "@/lib/traces/trajectory-view";

/** What was sent to the agent, as a bubble on the right; the agent's own steps are on the left. */
export default function UserMessage({ user, onClick }: { user: TrajectoryUserItem; onClick: () => void }) {
  const [open, toggle] = useOpenRow(user.key);
  const hoverProps = useLoadOnHover(...(user.isPartial ? [messagePath(user.spanId, user.position)] : []));
  return (
    <div className="flex justify-end pl-12">
      <div
        data-fold-row
        {...hoverProps}
        onClick={onClick}
        className="max-w-full cursor-pointer rounded-lg bg-muted px-3.5 py-2 transition-colors hover:bg-muted/70 light:bg-surface-down-2 light:hover:bg-surface-down-3"
      >
        <CollapsedTextWithMore
          text={user.text}
          expanded={open}
          onToggle={toggle}
          lineHeight={17}
          fullText={
            user.isPartial && <FullText spanId={user.spanId} position={user.position} part="text" start={user.text} />
          }
          className="light:text-foreground"
        />
      </div>
    </div>
  );
}

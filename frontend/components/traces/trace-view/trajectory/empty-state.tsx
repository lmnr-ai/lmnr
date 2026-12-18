import { times } from "lodash";
import { List, ListTree } from "lucide-react";

import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";

const SWITCH = {
  tree: { Icon: ListTree, label: "Switch to tree" },
  transcript: { Icon: List, label: "Switch to transcript" },
} as const;

function SwitchButton({ to }: { to: keyof typeof SWITCH }) {
  const [, setTab] = useTraceViewTab();
  const { Icon, label } = SWITCH[to];
  return (
    <Button
      variant="outlinePrimary"
      onClick={() => {
        track("traces", "view_switched", { from: "trajectory", to });
        setTab(to);
      }}
    >
      <Icon data-icon="inline-start" size={14} className="mr-1" />
      {label}
    </Button>
  );
}

/** A message in place of the trajectory, with a way to a view that can show the trace. */
export default function TrajectoryEmptyState({
  message,
  switchTo,
}: {
  message: string;
  switchTo?: keyof typeof SWITCH;
}) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center max-w-lg mx-auto">
      <span className="text-base text-secondary-foreground">{message}</span>
      {switchTo && <SwitchButton to={switchTo} />}
    </div>
  );
}

export const TrajectoryPlaceholder = () => (
  <div className="flex flex-1 flex-col">
    {times(3, (i) => (
      <div key={i} className="flex flex-col gap-2 w-full px-3 py-2">
        <Skeleton className="h-6 w-full" />
        <Skeleton className="h-60 w-full" />
      </div>
    ))}
  </div>
);

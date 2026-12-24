import { times } from "lodash";
import { ListTree } from "lucide-react";

import { useTraceViewTab } from "@/components/traces/trace-view/use-trace-view-tab";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { track } from "@/lib/posthog";

const SwitchToTree = () => {
  const [, setTab] = useTraceViewTab();
  return (
    <Button
      variant="outlinePrimary"
      onClick={() => {
        track("traces", "view_switched", { from: "trajectory", to: "tree" });
        setTab("tree");
      }}
    >
      <ListTree data-icon="inline-start" size={14} className="mr-1" />
      Switch to tree
    </Button>
  );
};

/** A message in place of the trajectory, with a way to the tree when that can show the trace. */
export default function TrajectoryEmptyState({ message, hasTree = false }: { message: string; hasTree?: boolean }) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center max-w-lg mx-auto">
      <span className="text-base text-secondary-foreground">{message}</span>
      {hasTree && <SwitchToTree />}
    </div>
  );
}

export const TrajectoryPlaceholder = () => (
  <div className="flex flex-1 flex-col px-2">
    {times(3, (i) => (
      <div key={i} className="mx-auto flex w-full max-w-3xl flex-col gap-2 py-2">
        <Skeleton className="h-6 w-full" />
        <Skeleton className="h-60 w-full" />
      </div>
    ))}
  </div>
);

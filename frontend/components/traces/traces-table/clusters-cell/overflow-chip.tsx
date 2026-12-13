import { TooltipPortal } from "@radix-ui/react-tooltip";

import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { type TraceCluster } from "@/lib/actions/traces/clusters";
import { getClusterColorById } from "@/lib/clusters/colors";
import { cn } from "@/lib/utils";

import { CHIP } from "./cluster-chip";

/** `+N` chip; hovering lists every cluster on the trace, like the tags cell tooltip. */
export default function OverflowChip({ hidden, clusters }: { hidden: number; clusters: TraceCluster[] }) {
  return (
    <Tooltip delayDuration={200}>
      <TooltipTrigger asChild>
        <span className={cn(CHIP, "flex-none cursor-default text-foreground-300")}>+{hidden}</span>
      </TooltipTrigger>
      <TooltipPortal>
        <TooltipContent side="bottom" className="max-h-48 overflow-y-auto border px-3 py-2">
          <div className="flex flex-col items-start gap-1.5 text-secondary-foreground">
            {clusters.map((cluster) => (
              <div key={cluster.id} className="flex items-center gap-2">
                <ClusterIcon iconVariant="box" color={getClusterColorById(cluster.id)} size={12} />
                <span className="text-xs">{cluster.name}</span>
              </div>
            ))}
          </div>
        </TooltipContent>
      </TooltipPortal>
    </Tooltip>
  );
}

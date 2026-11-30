import Link from "next/link";
import { type MouseEvent } from "react";

import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import { type TraceCluster } from "@/lib/actions/traces/clusters";
import { getClusterColorById } from "@/lib/clusters/colors";
import { clusterPath } from "@/lib/clusters/paths";
import { cn } from "@/lib/utils";

/** No container: the colored cluster icon marks each item, and the row gap separates them. */
export const CHIP = "flex h-5 min-w-0 items-center gap-1.5 text-sm text-foreground-200";

// The row opens its trace on click and middle-click; a cluster link must not trigger that too.
const stopRowNavigation = (e: MouseEvent) => e.stopPropagation();

/** Links to the cluster's page when `projectId` is given; the off-screen measuring copy renders it as plain text. */
export default function ClusterChip({
  cluster,
  projectId,
  className,
}: {
  cluster: TraceCluster;
  projectId?: string;
  className?: string;
}) {
  const content = (
    <>
      <ClusterIcon iconVariant="box" color={getClusterColorById(cluster.id)} size={14} />
      <span className="min-w-0 truncate">{cluster.name}</span>
    </>
  );

  if (!projectId) {
    return <span className={cn(CHIP, "max-w-full", className)}>{content}</span>;
  }

  return (
    <Link
      href={clusterPath(projectId, cluster.signalId, cluster.id)}
      title={cluster.name}
      onClick={stopRowNavigation}
      onAuxClick={stopRowNavigation}
      className={cn(
        CHIP,
        "max-w-full rounded-sm outline-none hover:text-foreground hover:underline focus-visible:ring-1 focus-visible:ring-ring",
        className
      )}
    >
      {content}
    </Link>
  );
}

"use client";

import { useParams } from "next/navigation";
import { useRef } from "react";

import { cn } from "@/lib/utils";

import ClusterChip, { CHIP } from "./cluster-chip";
import OverflowChip from "./overflow-chip";
import { useTraceClusters } from "./use-trace-clusters";
import { CLUSTER_GAP, useVisibleCount } from "./use-visible-count";

const GAP_STYLE = { columnGap: CLUSTER_GAP };

/** As many clusters as fit in two wrapped lines; the rest collapse into a `+N` whose tooltip lists them all. */
export default function ClustersCell({ traceId }: { traceId: string }) {
  const { projectId } = useParams();
  const { data: clusters } = useTraceClusters(traceId);
  const containerRef = useRef<HTMLDivElement>(null);
  const measureRef = useRef<HTMLDivElement>(null);
  const total = clusters?.length ?? 0;
  const visible = useVisibleCount(containerRef, measureRef, total);

  if (!clusters) return null;
  if (total === 0) return <span className="text-foreground-300">-</span>;

  const hidden = total - visible;

  return (
    <div ref={containerRef} className="relative w-full">
      {/* Off-screen copy at natural widths, measured to decide what fits. */}
      <div
        ref={measureRef}
        aria-hidden
        className="pointer-events-none invisible absolute top-0 left-0 flex whitespace-nowrap"
        style={GAP_STYLE}
      >
        {clusters.map((cluster) => (
          <ClusterChip key={cluster.id} cluster={cluster} className="max-w-none" />
        ))}
        <span className={cn(CHIP, "flex-none")}>+{total}</span>
      </div>
      <div className="flex max-h-10 flex-wrap overflow-hidden whitespace-normal" style={GAP_STYLE}>
        {clusters.slice(0, visible).map((cluster) => (
          <ClusterChip key={cluster.id} cluster={cluster} projectId={String(projectId)} />
        ))}
        {hidden > 0 && <OverflowChip hidden={hidden} clusters={clusters} />}
      </div>
    </div>
  );
}

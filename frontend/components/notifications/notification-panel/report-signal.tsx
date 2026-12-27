import Link from "next/link";

import { ReportChange } from "@/components/notifications/notification-panel/report-change";
import { ReportChart } from "@/components/notifications/notification-panel/report-chart";
import { type ReportSignal } from "@/components/notifications/notification-panel/utils";
import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import { getClusterColorById } from "@/lib/clusters/colors";

const pluralizeEvents = (count: number) => `${count} event${count !== 1 ? "s" : ""}`;

export const ReportSignalSection = ({ signal }: { signal: ReportSignal }) => (
  <div className="flex flex-col gap-2 border-t pt-4 min-w-0">
    <div className="flex items-baseline gap-2 min-w-0">
      {signal.link ? (
        <Link href={signal.link} className="text-[15px] font-semibold text-foreground hover:underline truncate">
          {signal.name}
        </Link>
      ) : (
        <span className="text-[15px] font-semibold text-foreground truncate">{signal.name}</span>
      )}
      <span className="text-xs text-muted-foreground shrink-0">{pluralizeEvents(signal.count)}</span>
      {signal.previousCount !== null && <ReportChange current={signal.count} previous={signal.previousCount} />}
    </div>
    <ReportChart buckets={signal.buckets} />
    {signal.summary && (
      <p className="text-sm leading-relaxed text-secondary-foreground break-words">{signal.summary}</p>
    )}
    {signal.clusters.length > 0 && (
      <div className="flex flex-col gap-1.5 mt-1">
        <span className="text-xs font-medium text-muted-foreground">Clusters</span>
        {signal.clusters.map((cluster) => (
          <div key={cluster.link} className="flex items-center gap-2 text-[13px] min-w-0">
            <ClusterIcon iconVariant="box" color={getClusterColorById(cluster.id)} />
            <Link href={cluster.link} className="text-foreground hover:underline truncate">
              {cluster.name}
            </Link>
            <span className="ml-auto text-xs text-muted-foreground shrink-0">{pluralizeEvents(cluster.count)}</span>
            <ReportChange current={cluster.count} previous={cluster.previousCount} />
          </div>
        ))}
      </div>
    )}
  </div>
);

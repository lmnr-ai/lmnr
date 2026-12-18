import { FileText } from "lucide-react";
import Link from "next/link";
import { type ReactNode, useEffect, useRef } from "react";

import { ReportChange } from "@/components/notifications/notification-panel/report-change";
import { SeverityIcon } from "@/components/notifications/notification-panel/severity-icon";
import { type FormattedNotification } from "@/components/notifications/notification-panel/utils";
import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import { type WebNotification } from "@/lib/actions/notifications";
import { getClusterColorById } from "@/lib/clusters/colors";
import { cn, formatRelativeTime } from "@/lib/utils";

const plural = (n: number, word: string) => `${n} ${word}${n !== 1 ? "s" : ""}`;

const KindIcon = ({ formatted }: { formatted: FormattedNotification }) => {
  if (formatted.kind === "alert") return <SeverityIcon severity={formatted.severity} />;
  if (formatted.kind === "cluster") {
    return <ClusterIcon iconVariant="box" color={getClusterColorById(formatted.clusterId)} />;
  }
  return <FileText className="size-3.5 shrink-0 text-muted-foreground/60" />;
};

const Headline = ({ formatted }: { formatted: FormattedNotification }) => {
  if (formatted.kind !== "report") return <>{formatted.headline}</>;
  return (
    <>
      {formatted.title}: {plural(formatted.eventCount, "event")}
      {formatted.previousEventCount !== null && (
        <span className="ml-1.5 font-normal">
          <ReportChange current={formatted.eventCount} previous={formatted.previousEventCount} />
        </span>
      )}
    </>
  );
};

const source = (formatted: FormattedNotification): string[] => {
  if (formatted.kind === "alert") {
    return formatted.extraFindings > 0
      ? [formatted.signalName, plural(formatted.extraFindings + 1, "finding")]
      : [formatted.signalName];
  }
  if (formatted.kind === "cluster") return [formatted.signalName, plural(formatted.numEvents, "event")];
  return [plural(formatted.signals.length, "signal")];
};

/** One line per notification. Alerts open their trace, clusters their cluster, reports the report dialog. */
export const NotificationRow = ({
  notification,
  formatted,
  onViewed,
  onOpenReport,
}: {
  notification: WebNotification;
  formatted: FormattedNotification;
  onViewed?: (id: string) => void;
  onOpenReport: () => void;
}) => {
  const isUnread = !notification.isRead;
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!isUnread || !onViewed) return;
    const el = ref.current;
    if (!el) return;

    const observer = new IntersectionObserver(
      ([entry]) => {
        if (entry.isIntersecting) {
          onViewed(notification.id);
          observer.disconnect();
        }
      },
      { threshold: 0.5 }
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [isUnread, notification.id, onViewed]);

  const body: ReactNode = (
    <>
      <div className="flex h-[18px] w-4 shrink-0 items-center justify-center">
        <KindIcon formatted={formatted} />
      </div>
      <div className="flex flex-col gap-0.5 min-w-0 flex-1">
        <span className={cn("text-[13px] leading-snug line-clamp-2 break-words", isUnread && "font-medium")}>
          <Headline formatted={formatted} />
        </span>
        <span className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
          {[...source(formatted), formatRelativeTime(notification.createdAt)].join(" · ")}
        </span>
      </div>
      <div className="flex h-[18px] w-1.5 shrink-0 items-center">
        {isUnread && <span className="size-1.5 rounded-full bg-orange-500" />}
      </div>
    </>
  );

  const className = cn(
    "flex w-full gap-2 px-3 py-2 text-left transition-colors hover:overlay-hover",
    isUnread && "bg-secondary/40"
  );

  return (
    <div ref={ref}>
      {formatted.kind === "report" ? (
        <button type="button" className={className} onClick={onOpenReport}>
          {body}
        </button>
      ) : (
        <Link href={formatted.kind === "alert" ? formatted.traceLink : formatted.clusterLink} className={className}>
          {body}
        </Link>
      )}
    </div>
  );
};

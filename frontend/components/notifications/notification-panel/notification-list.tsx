import { useMemo } from "react";

import { NotificationRow } from "@/components/notifications/notification-panel/notification-row";
import {
  dayGroup,
  type DayGroup,
  type FormattedNotification,
  isQuietReport,
  type ReportNotification,
} from "@/components/notifications/notification-panel/utils";
import { type WebNotification } from "@/lib/actions/notifications";

export interface NotificationEntry {
  notification: WebNotification;
  formatted: FormattedNotification;
}

const DAYS: DayGroup[] = ["Today", "Yesterday", "Earlier"];

/** Rows under Today / Yesterday / Earlier; each header counts that day's hidden quiet reports. */
export const NotificationList = ({
  visible,
  quiet,
  onViewed,
  onOpenReport,
}: {
  visible: NotificationEntry[];
  /** Hidden zero-event reports to count under their day; empty when the filter excludes reports. */
  quiet: NotificationEntry[];
  onViewed: (id: string) => void;
  onOpenReport: (report: ReportNotification) => void;
}) => {
  const days = useMemo(
    () =>
      DAYS.map((day) => ({
        day,
        rows: visible.filter(({ notification }) => dayGroup(notification.createdAt) === day),
        quiet: quiet.filter(({ notification }) => dayGroup(notification.createdAt) === day).length,
      })).filter((d) => d.rows.length > 0 || d.quiet > 0),
    [visible, quiet]
  );

  return (
    <div className="flex flex-col pb-2">
      {days.map(({ day, rows, quiet: quietCount }) => (
        <div key={day} className="flex flex-col">
          <div className="flex items-baseline gap-2 px-3 pt-3 pb-1 text-[11px]">
            <span className="font-medium text-muted-foreground">{day}</span>
            {quietCount > 0 && (
              <span className="text-muted-foreground/70">
                {quietCount} quiet report{quietCount > 1 ? "s" : ""} hidden
              </span>
            )}
          </div>
          {rows.map(({ notification, formatted }) => (
            <NotificationRow
              key={notification.id}
              notification={notification}
              formatted={formatted}
              onViewed={onViewed}
              onOpenReport={() => formatted.kind === "report" && onOpenReport(formatted)}
            />
          ))}
        </div>
      ))}
    </div>
  );
};

export const quietReports = (entries: NotificationEntry[] | undefined) =>
  entries?.filter(({ formatted }) => isQuietReport(formatted)) ?? [];

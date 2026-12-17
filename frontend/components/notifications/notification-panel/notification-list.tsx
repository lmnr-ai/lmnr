import { Fragment, useMemo } from "react";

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

/** Rows under Today / Yesterday / Earlier headers; each header counts that day's hidden quiet reports. */
export const NotificationList = ({
  visible,
  all,
  onViewed,
  onOpenReport,
}: {
  visible: NotificationEntry[];
  all: NotificationEntry[];
  onViewed: (id: string) => void;
  onOpenReport: (report: ReportNotification) => void;
}) => {
  const quietByDay = useMemo(() => {
    const byDay = new Map<DayGroup, number>();
    all.forEach(({ notification, formatted }) => {
      if (!isQuietReport(formatted)) return;
      const day = dayGroup(notification.createdAt);
      byDay.set(day, (byDay.get(day) ?? 0) + 1);
    });
    return byDay;
  }, [all]);

  return (
    <div className="flex flex-col pb-2">
      {visible.map(({ notification, formatted }, i) => {
        const day = dayGroup(notification.createdAt);
        const startsDay = i === 0 || dayGroup(visible[i - 1].notification.createdAt) !== day;
        const quiet = quietByDay.get(day) ?? 0;
        return (
          <Fragment key={notification.id}>
            {startsDay && (
              <div className="flex items-baseline gap-2 px-3 pt-3 pb-1 text-[11px]">
                <span className="font-medium text-muted-foreground">{day}</span>
                {quiet > 0 && (
                  <span className="text-muted-foreground/70">
                    {quiet} quiet report{quiet > 1 ? "s" : ""} hidden
                  </span>
                )}
              </div>
            )}
            <NotificationRow
              notification={notification}
              formatted={formatted}
              onViewed={onViewed}
              onOpenReport={() => formatted.kind === "report" && onOpenReport(formatted)}
            />
          </Fragment>
        );
      })}
    </div>
  );
};

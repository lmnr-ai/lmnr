import { ReportChange } from "@/components/notifications/notification-panel/report-change";
import { ReportSignalSection } from "@/components/notifications/notification-panel/report-signal";
import { type ReportNotification } from "@/components/notifications/notification-panel/utils";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { ScrollArea } from "@/components/ui/scroll-area";

const formatPeriodDay = (value: string) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
};

/** The full report, as the email shows it. Laid out like AnnouncementDetailsDialog. */
export const ReportDialog = ({
  report,
  onClose,
  onNavigate,
}: {
  report: ReportNotification | null;
  onClose: () => void;
  /** A link in the report was followed: close the dialog and the panel behind it. */
  onNavigate: () => void;
}) => (
  <Dialog open={report !== null} onOpenChange={(open) => !open && onClose()}>
    <DialogContent
      className="max-w-[640px] gap-0 overflow-hidden p-0 outline-none"
      onClickCapture={(e) => {
        if ((e.target as HTMLElement).closest("a")) onNavigate();
      }}
    >
      {report && (
        <ScrollArea
          className="max-h-[85vh]"
          viewportClassName="max-h-[85vh] scroll-fade-b scroll-fade-b-20 [&>div]:block! [&>div]:w-full!"
        >
          <div className="flex flex-col gap-5 p-6">
            <div className="flex flex-col gap-1">
              <DialogTitle className="text-xl font-semibold">{report.title}</DialogTitle>
              <DialogDescription className="text-[13px] text-muted-foreground">
                {report.projectName} · {formatPeriodDay(report.periodStart)} – {formatPeriodDay(report.periodEnd)} ·{" "}
                {report.eventCount} event{report.eventCount !== 1 ? "s" : ""}{" "}
                {report.previousEventCount !== null && (
                  <ReportChange current={report.eventCount} previous={report.previousEventCount} />
                )}
              </DialogDescription>
            </div>
            {report.signals.map((signal) => (
              <ReportSignalSection key={signal.link ?? signal.name} signal={signal} />
            ))}
          </div>
        </ScrollArea>
      )}
    </DialogContent>
  </Dialog>
);

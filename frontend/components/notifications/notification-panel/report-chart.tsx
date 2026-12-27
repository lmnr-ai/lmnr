import { type ReportSignal } from "@/components/notifications/notification-panel/utils";

/** The same per-signal event histogram the email report draws, from the report's buckets. */
export const ReportChart = ({ buckets }: { buckets: ReportSignal["buckets"] }) => {
  if (buckets.length === 0) return null;
  const max = Math.max(1, ...buckets.map((b) => b.value));
  return (
    <div className="flex flex-col gap-1">
      <div className="flex h-11 items-end gap-0.5">
        {buckets.map((b, i) => (
          <div
            key={i}
            title={`${b.label}: ${b.value}`}
            className="flex-1 min-h-px rounded-t-[2px] bg-primary/70"
            style={{ height: `${(b.value / max) * 100}%` }}
          />
        ))}
      </div>
      <div className="flex justify-between text-[11px] text-muted-foreground">
        <span>{buckets[0].label}</span>
        <span>{buckets[buckets.length - 1].label}</span>
      </div>
    </div>
  );
};

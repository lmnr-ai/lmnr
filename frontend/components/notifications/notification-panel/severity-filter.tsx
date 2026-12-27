import { cn } from "@/lib/utils";

export type SeverityFilterValue = "all" | "critical" | "warning" | "info";

export type SeverityFilterCounts = Record<SeverityFilterValue, number>;

const OPTIONS: { value: SeverityFilterValue; label: string }[] = [
  { value: "all", label: "All" },
  { value: "critical", label: "Critical" },
  { value: "warning", label: "Warning" },
  { value: "info", label: "Info" },
];

/** Same pills as the cluster list's Active | Resolved | Archived; a severity with nothing in it is hidden. */
export const SeverityFilter = ({
  value,
  onChange,
  counts,
}: {
  value: SeverityFilterValue;
  onChange: (next: SeverityFilterValue) => void;
  counts: SeverityFilterCounts;
}) => (
  <div role="radiogroup" aria-label="Severity" className="flex items-center gap-1.5 px-3 pb-2 shrink-0">
    {OPTIONS.filter((o) => o.value === "all" || o.value === value || counts[o.value] > 0).map((o) => (
      <button
        key={o.value}
        type="button"
        role="radio"
        aria-checked={value === o.value}
        onClick={() => onChange(o.value)}
        className={cn(
          "h-6 rounded-full border px-2.5 text-xs transition-colors",
          value === o.value
            ? "border-emphasis-4 bg-emphasis-2 text-foreground"
            : "text-secondary-foreground hover:overlay-hover"
        )}
      >
        {o.label}
        <span className="ml-1 text-muted-foreground">{counts[o.value] > 99 ? "99+" : counts[o.value]}</span>
      </button>
    ))}
  </div>
);

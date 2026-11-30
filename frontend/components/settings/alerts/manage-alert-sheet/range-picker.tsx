import { cn } from "@/lib/utils";

import { PREVIEW_RANGE_KEYS, type PreviewRange } from "./types";

interface RangePickerProps {
  /** Null while the chart is zoomed into a range of its own. */
  value: PreviewRange | null;
  onChange: (range: PreviewRange) => void;
}

/** How far back the preview looks. */
export default function RangePicker({ value, onChange }: RangePickerProps) {
  return (
    <div className="flex items-center gap-2">
      <div role="radiogroup" aria-label="Preview range" className="flex items-center gap-0.5">
        {PREVIEW_RANGE_KEYS.map((range) => (
          <button
            key={range}
            type="button"
            role="radio"
            aria-checked={range === value}
            onClick={() => onChange(range)}
            className={cn(
              "rounded px-2 py-0.5 text-xs tabular-nums transition-colors hover:text-foreground",
              range === value ? "bg-secondary font-medium text-foreground" : "text-muted-foreground"
            )}
          >
            {range}
          </button>
        ))}
      </div>
      {value === null && <span className="text-xs text-muted-foreground">Zoomed in</span>}
    </div>
  );
}

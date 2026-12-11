import { type ValueFormat, ValueFormatTypeSchema } from "@/lib/charts/value-format";
import { cn } from "@/lib/utils";

import { FORMATS } from "./constants";

interface ValueFormatButtonsProps {
  label: string;
  format?: ValueFormat;
  onChange: (format: ValueFormat | null) => void;
}

/** One column's format; none selected keeps the default, and clicking the selected one clears it. */
const ValueFormatButtons = ({ label, format, onChange }: ValueFormatButtonsProps) => (
  <div role="group" aria-label={label} className="grid grid-cols-5 gap-1.5">
    {ValueFormatTypeSchema.options.map((type) => {
      const { label: name, title, icon: Icon } = FORMATS[type];
      const selected = format?.type === type;
      return (
        <button
          key={type}
          type="button"
          aria-pressed={selected}
          title={selected ? `${title}. Click again for the default format.` : title}
          onClick={() => onChange(selected ? null : { type })}
          className={cn(
            "flex min-w-0 items-center gap-1.5 rounded-md border bg-background px-2 py-1.5 text-xs font-medium text-muted-foreground transition-colors hover:border-primary/50 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
            selected && "border-primary bg-primary/10 text-primary-text hover:border-primary hover:text-primary-text"
          )}
        >
          <Icon className="size-3.5 shrink-0" />
          <span className="truncate">{name}</span>
        </button>
      );
    })}
  </div>
);

export default ValueFormatButtons;

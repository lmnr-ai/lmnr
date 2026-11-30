import { Controller, useFormContext } from "react-hook-form";

import { SeverityIcon } from "@/components/notifications/notification-panel/severity-icon";
import { SEVERITY_LABELS } from "@/lib/actions/alerts/types";
import { cn } from "@/lib/utils";

import Field from "./field";
import { type AlertFormValues, SEVERITY_OPTIONS } from "./types";

export default function SeverityField() {
  const { control } = useFormContext<AlertFormValues>();
  return (
    <Field label="Severity" hint="The signal grades every event it detects. Only the severities picked here alert.">
      <Controller
        name="severities"
        control={control}
        render={({ field }) => (
          <div className="flex flex-wrap gap-2">
            {SEVERITY_OPTIONS.map((level) => {
              const on = field.value.includes(level);
              return (
                <button
                  key={level}
                  type="button"
                  aria-pressed={on}
                  onClick={() =>
                    field.onChange(SEVERITY_OPTIONS.filter((l) => (l === level ? !on : field.value.includes(l))))
                  }
                  className={cn(
                    "flex items-center gap-1.5 rounded-md border px-3 py-1.5 text-xs transition-colors",
                    on ? "border-primary bg-primary/5 text-foreground" : "text-secondary-foreground hover:overlay-hover"
                  )}
                >
                  <SeverityIcon severity={level} />
                  {SEVERITY_LABELS[level]}
                </button>
              );
            })}
          </div>
        )}
      />
    </Field>
  );
}

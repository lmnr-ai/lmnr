import { Controller, useFormContext } from "react-hook-form";

import { Switch } from "@/components/ui/switch";

import { type AlertFormValues } from "./types";

export default function SkipSimilarField() {
  const { control } = useFormContext<AlertFormValues>();
  return (
    <Controller
      name="skipSimilar"
      control={control}
      render={({ field }) => (
        <div className="flex items-center justify-between gap-4">
          <div className="flex flex-col gap-0.5">
            <span className="text-sm">Skip similar events</span>
            <span className="text-xs text-muted-foreground">
              Only the first of a group of semantically similar events alerts.
            </span>
          </div>
          <Switch checked={field.value} onCheckedChange={field.onChange} aria-label="Skip similar events" />
        </div>
      )}
    />
  );
}

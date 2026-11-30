import { Controller, useFormContext } from "react-hook-form";

import { Switch } from "@/components/ui/switch";

import { METRIC_META } from "../constants";
import { type MetricAlertFormValues } from "./types";

export default function SplitField() {
  const { control, watch } = useFormContext<MetricAlertFormValues>();
  const canSplit = METRIC_META[watch("metric")].splittable;
  const hint = canSplit
    ? "Each model is checked on its own and opens its own incident. Covers the 20 largest models."
    : "Not available for this metric.";

  return (
    <Controller
      name="splitByModel"
      control={control}
      render={({ field }) => (
        <div className="flex items-center justify-between gap-4">
          <div className="flex flex-col gap-0.5">
            <span className="text-sm">Split by model</span>
            <span className="text-xs text-muted-foreground">{hint}</span>
          </div>
          <Switch checked={field.value && canSplit} disabled={!canSplit} onCheckedChange={field.onChange} />
        </div>
      )}
    />
  );
}

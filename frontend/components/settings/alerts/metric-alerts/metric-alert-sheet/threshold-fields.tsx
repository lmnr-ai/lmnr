import { Controller, useFormContext } from "react-hook-form";

import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

import { isPerError } from "../utils";
import { thresholdUnit } from "./condition-options";
import Field from "./field";
import NumberInput from "./number-input";
import { type MetricAlertFormValues } from "./types";

/** Direction, warning and critical. */
export default function ThresholdFields() {
  const { control, register, watch } = useFormContext<MetricAlertFormValues>();
  const [metric, conditionType] = watch(["metric", "conditionType"]);
  const unit = thresholdUnit(metric, conditionType);

  return (
    <div className="flex flex-col gap-4">
      {!isPerError(conditionType) && (
        <Field label="Alert when the value is">
          <Controller
            name="direction"
            control={control}
            render={({ field }) => (
              <Select value={field.value} onValueChange={field.onChange}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="above">Above the threshold</SelectItem>
                  <SelectItem value="below">Below the threshold</SelectItem>
                </SelectContent>
              </Select>
            )}
          />
        </Field>
      )}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Field label="Warning">
          <NumberInput unit={unit} {...register("warning")} />
        </Field>
        <Field label="Critical">
          <NumberInput unit={unit} {...register("critical")} />
        </Field>
      </div>
      <p className="text-xs text-muted-foreground">
        Set a warning, a critical threshold, or both.
        {conditionType === "change" && " 100% is no change, 200% is double the earlier window."}
        {conditionType === "new" &&
          " An error is new on the day it first appears and the day after. It alerts once it fails more spans than this in the window."}
        {conditionType === "unusual" &&
          " Alerts only when the value is also outside what is usual at this time of day, learned from the last 28 days. Until there are 7 days of history the thresholds apply alone."}
        {conditionType === "escalating" &&
          " 100% is the error's busiest window of the 7 days before yesterday, 300% is three times that."}
      </p>
    </div>
  );
}

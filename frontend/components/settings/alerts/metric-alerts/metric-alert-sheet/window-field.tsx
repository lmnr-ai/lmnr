import { Controller, useFormContext } from "react-hook-form";

import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { WINDOW_MINUTES } from "@/lib/actions/alerts/metric-rule";

import { WINDOW_LABELS } from "../constants";
import Field from "./field";
import { type MetricAlertFormValues } from "./types";

/** The window a value is measured over. */
export default function WindowField() {
  const { control } = useFormContext<MetricAlertFormValues>();
  return (
    <Field label="Window">
      <Controller
        name="window"
        control={control}
        render={({ field }) => (
          <Select value={field.value} onValueChange={field.onChange}>
            <SelectTrigger>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {WINDOW_MINUTES.map((minutes) => (
                <SelectItem key={minutes} value={String(minutes)}>
                  Last {WINDOW_LABELS[String(minutes)]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      />
    </Field>
  );
}

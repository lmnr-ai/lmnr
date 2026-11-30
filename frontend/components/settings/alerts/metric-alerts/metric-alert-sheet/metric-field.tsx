import { useFormContext } from "react-hook-form";

import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { type Metric } from "@/lib/actions/alerts/metric-rule";

import { METRIC_GROUPS, METRIC_META } from "../constants";
import { isPerError } from "../utils";
import Field from "./field";
import { type MetricAlertFormValues } from "./types";

export default function MetricField() {
  const { watch, setValue, getValues } = useFormContext<MetricAlertFormValues>();
  const metric = watch("metric");

  const changeMetric = (next: Metric) => {
    setValue("metric", next, { shouldDirty: true });
    // Thresholds are in the metric's unit, so they do not carry over to another unit.
    if (METRIC_META[next].unit !== METRIC_META[metric].unit) {
      for (const field of ["warning", "critical", "resolve", "minChange"] as const) setValue(field, "");
    }
    if (!METRIC_META[next].splittable) setValue("splitByModel", false);
    // Only failed spans are grouped by error.
    if (next !== "span_errors" && isPerError(getValues("conditionType"))) {
      setValue("conditionType", "value");
      for (const field of ["warning", "critical", "resolve", "minChange"] as const) setValue(field, "");
    }
  };

  return (
    <Field label="Metric">
      <Select value={metric} onValueChange={changeMetric}>
        <SelectTrigger>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {METRIC_GROUPS.map((group) => (
            <SelectGroup key={group.label}>
              <SelectLabel className="pt-2 pb-1 text-[11px] font-medium text-muted-foreground">
                {group.label}
              </SelectLabel>
              {group.metrics.map((value) => (
                <SelectItem key={value} value={value}>
                  {METRIC_META[value].label}
                </SelectItem>
              ))}
            </SelectGroup>
          ))}
        </SelectContent>
      </Select>
    </Field>
  );
}

import { useFormContext } from "react-hook-form";

import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { COMPARE_TO, type CompareTo } from "@/lib/actions/alerts/metric-rule";

import { COMPARE_TO_LABELS } from "../constants";
import Field from "./field";
import { type MetricAlertFormValues } from "./types";

const FIXED = "fixed";

/** Condition type and comparison as one choice: a fixed number, or the same window some time earlier. */
export default function CompareField() {
  const { watch, setValue } = useFormContext<MetricAlertFormValues>();
  const [conditionType, compareTo] = watch(["conditionType", "compareTo"]);
  const current = conditionType === "value" ? FIXED : compareTo;

  const change = (next: string) => {
    const nextType = next === FIXED ? "value" : "change";
    if (next !== FIXED) setValue("compareTo", next as CompareTo, { shouldDirty: true });
    if (nextType === conditionType) return;
    setValue("conditionType", nextType, { shouldDirty: true });
    // A percentage of a baseline and a plain value are different numbers, so thresholds start over.
    for (const field of ["warning", "critical", "resolve"] as const) setValue(field, "");
  };

  return (
    <Field label="Compared with">
      <Select value={current} onValueChange={change}>
        <SelectTrigger>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={FIXED}>A fixed number</SelectItem>
          <SelectSeparator />
          {COMPARE_TO.map((shift) => (
            <SelectItem key={shift} value={shift}>
              The same window {COMPARE_TO_LABELS[shift]}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </Field>
  );
}

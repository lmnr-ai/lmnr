import { useFormContext } from "react-hook-form";

import { Select, SelectContent, SelectItem, SelectSeparator, SelectTrigger, SelectValue } from "@/components/ui/select";
import { COMPARE_TO, type CompareTo } from "@/lib/actions/alerts/metric-rule";

import { COMPARE_TO_LABELS } from "../constants";
import Field from "./field";
import { type ConditionType, type MetricAlertFormValues } from "./types";

const FIXED = "fixed";
const isPlain = (type: ConditionType) => type === "value" || type === "unusual";
const OWN_TYPE: Record<string, ConditionType> = { new: "new", escalating: "escalating", unusual: "unusual" };

/**
 * Condition type and comparison as one choice: a fixed number, what is usual
 * at this time of day, the same window some time earlier, or, for failed
 * spans, each error held against itself.
 */
export default function CompareField() {
  const { watch, setValue } = useFormContext<MetricAlertFormValues>();
  const [metric, conditionType, compareTo] = watch(["metric", "conditionType", "compareTo"]);
  const current = conditionType === "value" ? FIXED : conditionType === "change" ? compareTo : conditionType;

  const change = (next: string) => {
    const nextType: ConditionType = next === FIXED ? "value" : (OWN_TYPE[next] ?? "change");
    if (nextType === "change") setValue("compareTo", next as CompareTo, { shouldDirty: true });
    if (nextType === conditionType) return;
    setValue("conditionType", nextType, { shouldDirty: true });
    // A fixed and an unusual rule read the same thresholds. Between the others the numbers mean different things.
    if (isPlain(nextType) && isPlain(conditionType)) return;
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
          <SelectItem value="unusual">A fixed number and what is usual at this time of day</SelectItem>
          <SelectSeparator />
          {COMPARE_TO.map((shift) => (
            <SelectItem key={shift} value={shift}>
              The same window {COMPARE_TO_LABELS[shift]}
            </SelectItem>
          ))}
          {metric === "span_errors" && (
            <>
              <SelectSeparator />
              <SelectItem value="new">Per error: only new errors</SelectItem>
              <SelectItem value="escalating">Per error: its busiest window of the week before</SelectItem>
            </>
          )}
        </SelectContent>
      </Select>
    </Field>
  );
}

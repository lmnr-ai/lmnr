import { useFormContext } from "react-hook-form";

import { METRIC_META, UNIT_SUFFIX } from "../constants";
import Field from "./field";
import NumberInput from "./number-input";
import { type MetricAlertFormValues } from "./types";

/** For a condition that compares with a baseline: a small absolute move never counts, however large its percentage. */
export default function MinChangeField() {
  const { register, watch } = useFormContext<MetricAlertFormValues>();
  const hint =
    watch("conditionType") === "escalating"
      ? "Ignore an error that fails fewer spans more than before than this, so a move from 2 to 8 does not count as 400%."
      : "Ignore a change smaller than this amount, so a move from $0.10 to $0.40 does not count as +300%.";
  return (
    <Field label="Minimum change" hint={hint}>
      <NumberInput unit={UNIT_SUFFIX[METRIC_META[watch("metric")].unit]} min={0} {...register("minChange")} />
    </Field>
  );
}

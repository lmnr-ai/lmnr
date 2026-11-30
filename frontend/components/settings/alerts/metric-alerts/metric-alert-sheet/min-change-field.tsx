import { useFormContext } from "react-hook-form";

import { METRIC_META, UNIT_SUFFIX } from "../constants";
import Field from "./field";
import NumberInput from "./number-input";
import { type MetricAlertFormValues } from "./types";

/** Only for a change condition: a small absolute move never counts, however large its percentage. */
export default function MinChangeField() {
  const { register, watch } = useFormContext<MetricAlertFormValues>();
  return (
    <Field
      label="Minimum change"
      hint="Ignore a change smaller than this amount, so a move from $0.10 to $0.40 does not count as +300%."
    >
      <NumberInput unit={UNIT_SUFFIX[METRIC_META[watch("metric")].unit]} min={0} {...register("minChange")} />
    </Field>
  );
}

import { useFormContext } from "react-hook-form";

import { isPerError } from "../utils";
import CompareField from "./compare-field";
import MetricField from "./metric-field";
import MinChangeField from "./min-change-field";
import SplitField from "./split-field";
import ThresholdFields from "./threshold-fields";
import { type MetricAlertFormValues } from "./types";
import WindowField from "./window-field";

/** Every field of the rule on one screen: what is measured, what it is held against, and the thresholds. */
export default function RuleFields() {
  const { watch } = useFormContext<MetricAlertFormValues>();
  const conditionType = watch("conditionType");
  return (
    <div className="flex flex-col gap-4">
      <MetricField />
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <WindowField />
        <CompareField />
      </div>
      <ThresholdFields />
      {(conditionType === "change" || conditionType === "escalating") && <MinChangeField />}
      {!isPerError(conditionType) && conditionType !== "unusual" && <SplitField />}
    </div>
  );
}

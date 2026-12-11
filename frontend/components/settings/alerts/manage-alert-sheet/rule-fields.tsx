import { useFormContext } from "react-hook-form";

import { ALERT_TYPE } from "@/lib/actions/alerts/types";

import FiltersField from "./filters-field";
import SeverityField from "./severity-field";
import SignalField, { type SignalOption } from "./signal-field";
import SkipSimilarField from "./skip-similar-field";
import { type AlertFormValues } from "./types";

export interface RuleFieldsProps {
  /** Missing when the alert is bound to one signal. */
  signals?: SignalOption[];
  /** The picked signal's output schema, for the output filters. */
  schema: unknown;
}

/** Every field of the rule on one screen: what is watched, which events count, and how often to alert. */
export default function RuleFields({ signals, schema }: RuleFieldsProps) {
  const { watch } = useFormContext<AlertFormValues>();
  const [type, signalName] = watch(["type", "signalName"]);

  return (
    <div className="flex flex-col gap-4">
      {signals && <SignalField signals={signals} />}
      {type === ALERT_TYPE.SIGNAL_EVENT && (
        <>
          <SeverityField />
          <SkipSimilarField />
          {signalName && <FiltersField schema={schema} />}
        </>
      )}
    </div>
  );
}

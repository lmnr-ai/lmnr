import { ArrowLeft, ChevronUp, Pencil } from "lucide-react";
import { useState } from "react";
import { useFormContext } from "react-hook-form";

import { type MetricRuleInput } from "@/lib/actions/alerts/metric-rule";

import AdvancedFields from "./advanced-fields";
import NotifyStep, { type NotifyStepProps } from "./notify-step";
import ReviewPreview from "./review-preview";
import RuleFields from "./rule-fields";
import RuleSummary from "./rule-summary";
import { type MetricAlertFormValues } from "./types";

interface ReviewBodyProps {
  projectId: string;
  rule: MetricRuleInput;
  alertId?: string;
  notify: NotifyStepProps;
  /** The picked template's description, shown under the name. */
  description?: string;
  /** Open the rule fields from the start, e.g. for an empty rule. */
  editRule: boolean;
  /** Back to the templates. Missing when the sheet did not start from one. */
  onBack?: () => void;
}

/** Name, one card with the rule and how it would have behaved, then where it is sent. */
export default function ReviewBody({
  projectId,
  rule,
  alertId,
  notify,
  description,
  editRule,
  onBack,
}: ReviewBodyProps) {
  const { register } = useFormContext<MetricAlertFormValues>();
  const [editing, setEditing] = useState(editRule);

  return (
    <div className="flex flex-col gap-6">
      <div className="flex gap-2">
        {onBack && (
          <button
            type="button"
            aria-label="Back to templates"
            onClick={onBack}
            className="-ml-1 flex size-7 shrink-0 items-center justify-center rounded-md text-secondary-foreground hover:overlay-hover hover:text-foreground"
          >
            <ArrowLeft className="size-4" />
          </button>
        )}
        <div className="flex min-w-0 flex-1 flex-col gap-1 pt-0.5">
          <input
            aria-label="Name"
            placeholder="Name this alert"
            className="bg-transparent text-base font-medium outline-none placeholder:text-muted-foreground"
            {...register("name")}
          />
          {description && <p className="text-sm text-muted-foreground">{description}</p>}
        </div>
      </div>
      <div className="flex flex-col gap-5 rounded-lg p-4 overlay-hover">
        <div className="flex items-start justify-between gap-4">
          <RuleSummary rule={rule} />
          <button
            type="button"
            onClick={() => setEditing(!editing)}
            className="flex shrink-0 items-center gap-1.5 pt-0.5 text-xs text-secondary-foreground hover:text-foreground"
          >
            {editing ? <ChevronUp className="size-3" /> : <Pencil className="size-3" />}
            {editing ? "Done" : "Edit"}
          </button>
        </div>
        {editing && (
          <div className="flex flex-col gap-4">
            <RuleFields />
            <AdvancedFields />
          </div>
        )}
        <ReviewPreview projectId={projectId} rule={rule} alertId={alertId} />
      </div>
      <div className="flex flex-col gap-3">
        <h3 className="text-sm font-medium">Notify</h3>
        <NotifyStep {...notify} compact />
      </div>
    </div>
  );
}

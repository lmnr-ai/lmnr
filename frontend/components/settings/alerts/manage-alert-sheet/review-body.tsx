import { ChevronUp, Pencil } from "lucide-react";
import { useState } from "react";
import { useFormContext, useWatch } from "react-hook-form";

import { ALERT_TYPE } from "@/lib/actions/alerts/types";

import NameField from "./name-field";
import NotifyFields from "./notify-fields";
import RuleFields, { type RuleFieldsProps } from "./rule-fields";
import RulePreview from "./rule-preview";
import RuleSummary from "./rule-summary";
import { type AlertFormValues } from "./types";

interface ReviewBodyProps extends RuleFieldsProps {
  projectId: string;
  workspaceId: string;
  userEmail: string;
  integrationId?: string | null;
  signalId?: string;
  /** Open the rule fields from the start, e.g. when there is no signal yet. */
  editRule: boolean;
}

/** Name, one card with the rule and how it would have behaved, then where it is sent. */
export default function ReviewBody({
  projectId,
  workspaceId,
  userEmail,
  integrationId,
  signalId,
  editRule,
  ...ruleFields
}: ReviewBodyProps) {
  const { control } = useFormContext<AlertFormValues>();
  const values = useWatch({ control }) as AlertFormValues;
  const [editing, setEditing] = useState(editRule);
  // A cluster alert bound to one signal has nothing left to change.
  const hasFields = !!ruleFields.signals || values.type === ALERT_TYPE.SIGNAL_EVENT;

  return (
    <div className="flex flex-col gap-6">
      <NameField />
      <div className="flex flex-col gap-5 rounded-lg p-4 overlay-hover">
        <div className="flex items-start justify-between gap-4">
          <RuleSummary {...values} />
          {hasFields && (
            <button
              type="button"
              onClick={() => setEditing(!editing)}
              className="flex shrink-0 items-center gap-1.5 pt-0.5 text-xs text-secondary-foreground hover:text-foreground"
            >
              {editing ? <ChevronUp className="size-3" /> : <Pencil className="size-3" />}
              {editing ? "Done" : "Edit"}
            </button>
          )}
        </div>
        {editing && hasFields && <RuleFields {...ruleFields} />}
        <RulePreview projectId={projectId} signalId={signalId} schema={ruleFields.schema} />
      </div>
      <div className="flex flex-col gap-3">
        <h3 className="text-sm font-medium">Notify</h3>
        <NotifyFields workspaceId={workspaceId} userEmail={userEmail} integrationId={integrationId} />
      </div>
    </div>
  );
}

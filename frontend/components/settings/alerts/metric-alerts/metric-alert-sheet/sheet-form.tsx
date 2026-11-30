"use client";

import { Loader2 } from "lucide-react";
import { useState } from "react";
import { FormProvider, useForm, useWatch } from "react-hook-form";

import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { type MetricAlert, MetricRuleSchema, wholeNumberError } from "@/lib/actions/alerts/metric-rule";

import { useRuleCheck } from "../use-rule-requests";
import { cadenceLine, conditionSummary } from "../utils";
import { toRule } from "./form-rule";
import ReviewBody from "./review-body";
import TemplateStep from "./template-step";
import { BLANK_TEMPLATE, type FormTemplate } from "./templates";
import { type MetricAlertFormValues } from "./types";
import { useSaveMetricAlert } from "./use-save-metric-alert";
import { useTemplateSuggestions } from "./use-template-suggestions";

interface SheetFormProps {
  projectId: string;
  workspaceId: string;
  userEmail: string;
  integrationId?: string | null;
  slackAvailable: boolean;
  alert?: MetricAlert | null;
  defaultValues: MetricAlertFormValues;
  skipTemplate: boolean;
  onSaved: () => void;
  onClose: () => void;
}

/** A template, then one screen with the rule, its preview and its destinations. */
export default function SheetForm({ alert, defaultValues, skipTemplate, onSaved, onClose, ...props }: SheetFormProps) {
  const { projectId, workspaceId, userEmail, integrationId, slackAvailable } = props;
  const [picked, setPicked] = useState<FormTemplate | null>(null);
  // Problems are named only once Create has been pressed, then kept current until fixed.
  const [attempted, setAttempted] = useState(false);
  const picking = !skipTemplate && !picked;

  const form = useForm<MetricAlertFormValues>({ defaultValues });
  const values = useWatch({ control: form.control }) as MetricAlertFormValues;
  const rule = toRule(values);
  const parsed = MetricRuleSchema.safeParse(rule);
  const check = useRuleCheck(projectId, rule, { enabled: !picking });
  const error =
    (values.name.trim() === "" ? "Name the alert." : undefined) ??
    (parsed.success ? undefined : wholeNumberError(parsed.error)) ??
    check.error;
  const save = useSaveMetricAlert({ projectId, userEmail, integrationId, alert, onSaved });
  const suggestions = useTemplateSuggestions(projectId, !skipTemplate);

  const pick = (template: FormTemplate) => {
    form.reset({ ...defaultValues, ...template.values, ...suggestions[template.id] });
    setPicked(template);
    setAttempted(false);
  };

  const onSubmit = async (submitted: MetricAlertFormValues) => {
    if (picking) return;
    setAttempted(true);
    if (error || check.isChecking) return;
    if (await save(submitted)) onClose();
  };

  const summary = parsed.success ? conditionSummary(parsed.data) : "";
  const notify = { workspaceId, userEmail, integrationId, slackAvailable, summary };

  return (
    <FormProvider {...form}>
      <form className="flex flex-1 flex-col overflow-hidden" onSubmit={form.handleSubmit(onSubmit)}>
        <ScrollArea className="flex-1">
          <div className="p-4 pb-24">
            {picking ? (
              <TemplateStep suggestions={suggestions} onPick={pick} />
            ) : (
              <ReviewBody
                projectId={projectId}
                rule={rule}
                alertId={alert?.id}
                notify={notify}
                onBack={skipTemplate ? undefined : () => setPicked(null)}
                description={picked && picked !== BLANK_TEMPLATE ? picked.description : undefined}
                editRule={!!alert || picked === BLANK_TEMPLATE}
              />
            )}
          </div>
        </ScrollArea>
        {!picking && (
          <div className="flex items-center gap-3 border-t px-4 py-3">
            <p className="min-w-0 flex-1 text-xs text-muted-foreground" aria-live="polite">
              {attempted && error ? (
                <span className="text-destructive-text">{error}</span>
              ) : (
                check.cadence && cadenceLine(check.cadence)
              )}
            </p>
            <Button type="submit" disabled={form.formState.isSubmitting}>
              {form.formState.isSubmitting && <Loader2 className="mr-2 size-4 animate-spin" />}
              {alert ? "Save" : "Create alert"}
            </Button>
          </div>
        )}
      </form>
    </FormProvider>
  );
}

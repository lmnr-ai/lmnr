"use client";

import { Loader2 } from "lucide-react";
import { useMemo, useState } from "react";
import { FormProvider, useForm, useWatch } from "react-hook-form";
import useSWR from "swr";

import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { ALERT_TYPE, type AlertWithDetails } from "@/lib/actions/alerts/types";
import { type Signal, type SignalRow } from "@/lib/actions/signals";
import { swrFetcher } from "@/lib/api/fetch-api";

import ReviewBody from "./review-body";
import { type AlertFormValues } from "./types";
import { useSaveAlert } from "./use-save-alert";
import { alertName, hasEmptyFilterValue } from "./utils";

interface AlertFormProps {
  projectId: string;
  workspaceId: string;
  integrationId?: string | null;
  alert?: AlertWithDetails | null;
  userEmail: string;
  fixedSignalId?: string;
  signals: SignalRow[];
  boundSignal?: Signal;
  previousFilterIds: string[];
  defaultValues: AlertFormValues;
  onSaved: () => void;
  onClose: () => void;
}

/** One screen with the rule, its preview and its destinations. The list's Add picks the trigger. */
export function AlertForm({ alert, defaultValues, signals, boundSignal, onSaved, onClose, ...props }: AlertFormProps) {
  const { projectId, workspaceId, userEmail, integrationId, fixedSignalId, previousFilterIds } = props;
  // Problems are named only once Create has been pressed, then kept current until fixed.
  const [attempted, setAttempted] = useState(false);

  const form = useForm<AlertFormValues>({ defaultValues });
  const values = useWatch({ control: form.control }) as AlertFormValues;

  // Keep the bound signal selectable even when it is outside the paginated list.
  const signalOptions = useMemo(
    () => (boundSignal && !signals.some((s) => s.id === boundSignal.id) ? [boundSignal, ...signals] : signals),
    [signals, boundSignal]
  );
  const signal = signalOptions.find((s) => s.name === values.signalName);
  const { data: signalDetails } = useSWR<{ structuredOutput?: unknown }>(
    signal ? `/api/projects/${projectId}/signals/${signal.id}` : null,
    swrFetcher
  );

  const isEvent = values.type === ALERT_TYPE.SIGNAL_EVENT;
  const error =
    (!signal ? "Pick a signal." : undefined) ??
    (isEvent && values.severities.length === 0 ? "Pick at least one severity." : undefined) ??
    (isEvent && hasEmptyFilterValue(values) ? "Fill in every output filter value." : undefined) ??
    (alertName(values) === "" ? "Name the alert." : undefined);
  const save = useSaveAlert({ projectId, userEmail, integrationId, alert, previousFilterIds, onSaved });

  const onSubmit = async () => {
    setAttempted(true);
    if (error || !signal) return;
    if (await save(form.getValues(), signal.id)) onClose();
  };

  return (
    <FormProvider {...form}>
      <form
        className="flex flex-1 flex-col overflow-hidden"
        onSubmit={form.handleSubmit(onSubmit, () => setAttempted(true))}
      >
        <ScrollArea className="flex-1">
          <div className="p-4 pb-24">
            <ReviewBody
              projectId={projectId}
              workspaceId={workspaceId}
              userEmail={userEmail}
              integrationId={integrationId}
              signalId={signal?.id}
              signals={fixedSignalId ? undefined : signalOptions}
              schema={signalDetails?.structuredOutput}
              editRule={!!alert || !values.signalName}
            />
          </div>
        </ScrollArea>
        <div className="flex items-center gap-3 border-t px-4 py-3">
          <p className="min-w-0 flex-1 text-xs text-destructive-text" aria-live="polite">
            {attempted && error}
          </p>
          <Button type="submit" disabled={form.formState.isSubmitting}>
            {form.formState.isSubmitting && <Loader2 className="mr-2 size-4 animate-spin" />}
            {alert ? "Save" : "Create alert"}
          </Button>
        </div>
      </form>
    </FormProvider>
  );
}

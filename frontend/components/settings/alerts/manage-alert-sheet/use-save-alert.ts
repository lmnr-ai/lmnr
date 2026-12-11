import { useCallback } from "react";

import { ALERT_TARGET_TYPE, ALERT_TYPE, type AlertWithDetails } from "@/lib/actions/alerts/types";
import { fetchApi } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";
import { track } from "@/lib/posthog";

import { syncAlertFilters } from "../sync-alert-filters";
import { type AlertFormValues } from "./types";
import { alertName } from "./utils";

interface SaveOptions {
  projectId: string;
  userEmail: string;
  integrationId?: string | null;
  /** The alert being edited, or nothing when creating. */
  alert?: AlertWithDetails | null;
  previousFilterIds: string[];
  onSaved: () => void;
}

const targetsOf = (values: AlertFormValues, { integrationId, alert, userEmail }: SaveOptions) => {
  const slack = integrationId
    ? values.slackChannels.map((channel) => ({
        type: ALERT_TARGET_TYPE.SLACK,
        integrationId,
        channelId: channel.id,
        channelName: channel.name,
      }))
    : // Slack targets the form could not show, because Slack is disconnected, are kept.
      (alert?.targets ?? [])
        .filter((target) => target.type === ALERT_TARGET_TYPE.SLACK)
        .map((target) => ({
          type: ALERT_TARGET_TYPE.SLACK,
          integrationId: target.integrationId ?? undefined,
          channelId: target.channelId ?? undefined,
          channelName: target.channelName ?? undefined,
        }));
  const email = values.emailEnabled && userEmail ? [{ type: ALERT_TARGET_TYPE.EMAIL, email: userEmail }] : [];
  return [...slack, ...email];
};

/** Creates or updates an alert, then its output filters. Resolves to whether the alert was saved. */
export const useSaveAlert = (options: SaveOptions) => {
  const { toast } = useToast();
  const { projectId, alert, previousFilterIds, onSaved } = options;

  return useCallback(
    async (values: AlertFormValues, signalId: string): Promise<boolean> => {
      const name = alertName(values);
      const isEvent = values.type === ALERT_TYPE.SIGNAL_EVENT;
      // Absence of `disabled` means active.
      const disabled = values.disabled ? { disabled: true } : {};
      const { data, error } = await fetchApi<{ id: string }>(
        `/api/projects/${projectId}/alerts${alert ? `/${alert.id}` : ""}`,
        {
          method: alert ? "PATCH" : "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            ...(alert && { action: "update" }),
            name,
            type: values.type,
            sourceId: signalId,
            targets: targetsOf(values, options),
            metadata: isEvent
              ? {
                  severities: [...new Set(values.severities)].sort((a, b) => a - b),
                  skipSimilar: values.skipSimilar,
                  ...disabled,
                }
              : disabled,
          }),
        }
      );
      if (error !== null) {
        toast({ variant: "destructive", title: alert ? "Alert not saved" : "Alert not created", description: error });
        return false;
      }

      // A failed filter sync must not re-send the alert itself, which would duplicate it.
      let filterError: string | null = null;
      const filters = values.alertFilters.filter((g) => g.filters.length > 0);
      if (isEvent && (filters.length > 0 || previousFilterIds.length > 0)) {
        try {
          await syncAlertFilters(projectId, alert?.id ?? data.id, filters, alert ? previousFilterIds : []);
        } catch (e) {
          filterError = e instanceof Error ? e.message : "Failed to sync alert filters.";
        }
      }

      toast(
        filterError
          ? {
              variant: "destructive",
              title: alert ? "Alert updated, but filters failed to sync" : "Alert created, but filters failed to sync",
              description: `${filterError} Reopen the alert to retry configuring filters.`,
            }
          : {
              title: alert ? "Alert updated" : "Alert created",
              description: alert ? `"${name}" has been updated.` : `"${name}" is now active.`,
            }
      );
      track("alerts", alert ? "updated" : "created", {
        type: values.type,
        has_slack: values.slackChannels.length > 0,
        slack_channel_count: values.slackChannels.length,
        has_email: values.emailEnabled,
      });
      onSaved();
      return true;
    },
    // `options` is rebuilt every render; its fields are what matter.
    // oxlint-disable-next-line react-hooks/exhaustive-deps
    [projectId, alert, previousFilterIds, onSaved, options.integrationId, options.userEmail, toast]
  );
};

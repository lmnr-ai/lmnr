import { ALERT_TYPE, SEVERITY_LABELS, type SeverityLevel } from "@/lib/actions/alerts/types";

import { type AlertFormValues, SEVERITY_OPTIONS } from "./types";

/** Most severe first, as the rule sentence and the name read them. */
export const sortSeverities = (severities: SeverityLevel[]) => [...new Set(severities)].sort((a, b) => b - a);

export const coversEverySeverity = (severities: SeverityLevel[]) =>
  SEVERITY_OPTIONS.every((s) => severities.includes(s));

/** A name that follows the rule, e.g. "Login issues: warning and critical events". */
export const suggestedName = (values: Pick<AlertFormValues, "type" | "severities" | "signalName">) => {
  const what =
    values.type === ALERT_TYPE.NEW_CLUSTER
      ? "new clusters"
      : coversEverySeverity(values.severities)
        ? "every event"
        : `${sortSeverities(values.severities)
            .map((s) => SEVERITY_LABELS[s].toLowerCase())
            .join(" and ")} events`.trimStart();
  return values.signalName ? `${values.signalName}: ${what}` : what.charAt(0).toUpperCase() + what.slice(1);
};

export const alertName = (values: AlertFormValues) => (values.autoName ? suggestedName(values) : values.name.trim());

export const hasEmptyFilterValue = (values: Pick<AlertFormValues, "alertFilters">) =>
  values.alertFilters.some((group) => group.filters.some((f) => String(f.value ?? "").trim() === ""));

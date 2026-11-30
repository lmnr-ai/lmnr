import { type MetricAlert, type MetricRule, type MetricRuleInput } from "@/lib/actions/alerts/metric-rule";

import { COMPARE_TO_LABELS, METRIC_META, WINDOW_LABELS } from "./constants";

const usd = (value: number) => {
  const digits = Math.abs(value) >= 100 ? 0 : Math.abs(value) >= 1 ? 2 : 4;
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: Math.min(digits, 2),
    maximumFractionDigits: digits,
  }).format(value);
};

const plain = (value: number, digits = 2) =>
  new Intl.NumberFormat("en-US", { maximumFractionDigits: digits }).format(value);

/** A value of the metric itself, in its own unit. */
export const formatMetricValue = (metric: MetricRule["metric"], value: number): string => {
  switch (METRIC_META[metric].unit) {
    case "usd":
      return usd(value);
    case "percent":
      return `${plain(value)}%`;
    case "seconds":
      return value < 1 ? `${plain(value * 1000, 0)} ms` : `${plain(value)} s`;
    case "tokens":
    case "spans":
    case "calls":
      return plain(value, 0);
  }
};

/** A change or escalating rule compares a percentage of a baseline; the others compare the metric. */
export const isRelative = (rule: Pick<MetricRuleInput, "condition">) =>
  rule.condition.type === "change" || rule.condition.type === "escalating";

/** Conditions that check every error on its own instead of the project's total. */
export const isPerError = (type: MetricRuleInput["condition"]["type"]) => type === "new" || type === "escalating";

/** A number held against the thresholds: a threshold, or a checked value. */
export const formatRuleValue = (rule: Pick<MetricRuleInput, "metric" | "condition">, value: number): string =>
  isRelative(rule) ? `${plain(value, 0)}%` : formatMetricValue(rule.metric, value);

export const windowKey = (rule: Pick<MetricRule, "window">): string => String(rule.window.minutes);

/** One line that says what the rule watches, e.g. "Total cost over 1 hour above $5.00". */
export const conditionSummary = (rule: MetricRule): string => {
  const label = METRIC_META[rule.metric].label;
  const first = rule.warning ?? rule.critical;
  const threshold = first == null ? "" : formatRuleValue(rule, first);
  const over = `over ${WINDOW_LABELS[windowKey(rule)] ?? "the window"}`;

  if (rule.condition.type === "new") return `A new error with more than ${threshold} failed spans ${over}`;
  if (rule.condition.type === "escalating")
    return `An error ${over} above ${threshold} of its busiest window of the week before`;

  const against = rule.condition.type === "change" ? ` of ${COMPARE_TO_LABELS[rule.condition.compareTo]}` : "";
  const unusual = rule.condition.type === "unusual" ? " and unusual for the time of day" : "";
  const summary = `${label} ${over} ${rule.direction} ${threshold}${against}${unusual}`;
  return rule.groupBy === "model" ? `${summary} · by model` : summary;
};

/** Lowercases the first letter, unless the text opens with an acronym such as "LLM". */
export const lowerFirst = (text: string) =>
  /^[A-Z]{2}/.test(text) ? text : text.charAt(0).toLowerCase() + text.slice(1);

export type AlertStatusTone = "ok" | "warning" | "critical" | "muted";

export interface AlertStatus {
  label: string;
  tone: AlertStatusTone;
}

export const isSnoozed = (rule: Pick<MetricRule, "snoozedUntil">, now = Date.now()) =>
  !!rule.snoozedUntil && new Date(rule.snoozedUntil).getTime() > now;

export const alertStatus = (alert: Pick<MetricAlert, "rule" | "level">): AlertStatus => {
  if (alert.rule.disabled) return { label: "Muted", tone: "muted" };
  if (alert.level === "critical") return { label: "Critical", tone: "critical" };
  if (alert.level === "warning") return { label: "Warning", tone: "warning" };
  return { label: "OK", tone: "ok" };
};

export const formatMinutes = (minutes: number): string => {
  if (minutes < 60) return `${minutes} min`;
  const hours = minutes / 60;
  return Number.isInteger(hours) ? `${hours} h` : `${plain(hours, 1)} h`;
};

export const cadenceLine = (cadence: { checkIntervalMinutes: number; firesAfterMinutes: number }) =>
  `Checked every ${formatMinutes(cadence.checkIntervalMinutes)}. Fires after about ${formatMinutes(cadence.firesAfterMinutes)}.`;

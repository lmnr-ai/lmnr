import { z } from "zod/v4";

import { type AlertTarget } from "./types";

// Client-safe: no server imports, so the alert form can read these values.

export const METRIC_ALERT_TYPE = "METRIC";

export const METRICS = [
  "span_count",
  "span_errors",
  "span_error_rate",
  "total_cost",
  "input_tokens",
  "output_tokens",
  "total_tokens",
  "llm_calls",
  "llm_errors",
  "llm_error_rate",
  "llm_no_cost_rate",
  "llm_no_tokens_rate",
  "llm_latency_p50",
  "llm_latency_p95",
] as const;
export type Metric = (typeof METRICS)[number];

export const WINDOW_MINUTES = [5, 15, 30, 60, 1440] as const;
export const COMPARE_TO = ["5m", "15m", "30m", "1h", "1d", "1w", "30d"] as const;
export type CompareTo = (typeof COMPARE_TO)[number];

const WindowSchema = z.object({ minutes: z.number().int().positive() }).strict();

const ConditionSchema = z.discriminatedUnion("type", [
  z.object({ type: z.literal("value") }),
  z.object({ type: z.literal("change"), compareTo: z.enum(COMPARE_TO) }),
  // Both need `groupBy: "error_group"`: each error is checked on its own.
  z.object({ type: z.literal("new") }),
  z.object({ type: z.literal("escalating") }),
  // The thresholds, and also outside what is usual at this time of day.
  z.object({ type: z.literal("unusual") }),
]);

/**
 * Shape of a metric rule in `alerts.metadata`. Mirrors `Rule` in
 * app-server/src/metric_alerts/rule.rs, which also owns the checks between
 * fields (see `parseMetricRule`).
 */
export const MetricRuleSchema = z.object({
  metric: z.enum(METRICS),
  groupBy: z.enum(["model", "error_group"]).nullish(),
  window: WindowSchema,
  condition: ConditionSchema,
  direction: z.enum(["above", "below"]).default("above"),
  warning: z.number().nullish(),
  critical: z.number().nullish(),
  resolve: z.number().nullish(),
  minChange: z.number().nullish(),
  checksInARow: z.number().int("Checks in a row must be a whole number").default(3),
  minCalls: z
    .number()
    .int("The minimum number of calls must be a whole number")
    .min(0, "The minimum number of calls cannot be negative")
    .default(50),
  onNoData: z.enum(["skip", "zero", "alert"]).nullish(),
  snoozedUntil: z.iso.datetime({ offset: true }).nullish(),
  disabled: z.boolean().optional(),
});

export type MetricRule = z.infer<typeof MetricRuleSchema>;

/** For saving: a key the rule does not have is refused instead of dropped, so a mistyped one is noticed. */
export const MetricRuleWriteSchema = MetricRuleSchema.strict();

const COUNT_FIELDS: PropertyKey[] = ["checksInARow", "minCalls"];

/** The message for a count that is not a whole number, which the engine would refuse less plainly. */
export const wholeNumberError = (error: z.ZodError): string | undefined =>
  error.issues.find((issue) => COUNT_FIELDS.includes(issue.path[0]))?.message;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/**
 * A stored rule with a partial one laid over it. Keys replace stored keys, and
 * `condition` is merged one level down, so `{ condition: { compareTo: "1d" } }`
 * changes what a change rule compares with and keeps its type.
 */
export const mergeRulePatch = (
  stored: Record<string, unknown>,
  patch: Record<string, unknown> | null | undefined
): Record<string, unknown> => {
  const merged = { ...stored, ...patch };
  if (isRecord(stored.condition) && isRecord(patch?.condition)) {
    merged.condition = { ...stored.condition, ...patch.condition };
  }
  return merged;
};
export type MetricRuleInput = z.input<typeof MetricRuleSchema>;
export type MetricRuleCondition = MetricRule["condition"];

export type MetricAlertLevel = "ok" | "warning" | "critical";

export interface MetricAlert {
  id: string;
  name: string;
  projectId: string;
  createdAt: string;
  rule: MetricRule;
  targets: AlertTarget[];
  /** Worst level across the rule's groups. */
  level: MetricAlertLevel;
  /** Groups of a split rule that are firing now. */
  firingGroups: string[];
}

export interface MetricAlertIncident {
  id: string;
  group: string;
  /** The error's name when `group` is the key of an error group that is still known. */
  groupTitle?: string;
  /** Set for an error group: whether the project muted it until it escalates. */
  groupMuted?: boolean;
  level: MetricAlertLevel;
  peakLevel: MetricAlertLevel;
  peakValue: number;
  openedAt: string;
  escalatedAt: string | null;
  reopenedAt: string | null;
  resolvedAt: string | null;
}

export interface MetricAlertDetail extends MetricAlert {
  incidents: MetricAlertIncident[];
}

export interface RuleCadence {
  checkIntervalMinutes: number;
  firesAfterMinutes: number;
}

export interface PreviewPoint {
  at: string;
  value: number | null;
  /** Where an `unusual` rule starts alerting at this point, once it has a usual range. */
  threshold?: number;
}

export interface PreviewIncident {
  openedAt: string;
  resolvedAt: string | null;
  peakLevel: MetricAlertLevel;
  peakValue: number;
  transitions: { kind: string; level: MetricAlertLevel; at: string }[];
}

export interface PreviewGroup {
  group: string;
  /** What to call the group when `group` is the key of an error group. */
  title?: string;
  points: PreviewPoint[];
  incidents: PreviewIncident[];
}

/** Mirrors `Preview` in app-server/src/metric_alerts/preview.rs. */
export interface MetricRulePreview extends RuleCadence {
  firedCount: number;
  groups: PreviewGroup[];
}

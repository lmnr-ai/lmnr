"use client";

import { TriangleAlert } from "lucide-react";
import { type ReactNode, useState } from "react";

import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import { Skeleton } from "@/components/ui/skeleton";
import { type MetricRuleInput } from "@/lib/actions/alerts/metric-rule";

import { METRIC_META, NOISY_FIRES_PER_WEEK, PREVIEW_HOURS } from "../constants";
import RuleChart from "../rule-chart";
import { useRulePreview } from "../use-rule-requests";
import { lowerFirst } from "../utils";

interface ReviewPreviewProps {
  projectId: string;
  rule: MetricRuleInput;
  alertId?: string;
}

const times = (count: number) => (count === 1 ? "once" : `${count} times`);

/** Same height as the chart, so the panel does not jump while the preview loads or changes. */
const Placeholder = ({ children }: { children: ReactNode }) => (
  <div className="flex h-40 items-center justify-center rounded-md px-3 text-center text-xs text-muted-foreground overlay-hover">
    {children}
  </div>
);

/** The rule replayed on the last 7 days: a count, a chart, and a warning when it is noisy. */
export default function ReviewPreview({ projectId, rule, alertId }: ReviewPreviewProps) {
  const hasThresholds = rule.warning != null || rule.critical != null;
  // Without thresholds the series is still worth seeing: read it with one no value reaches.
  const fetched = hasThresholds
    ? rule
    : { ...rule, direction: "above" as const, warning: 1e15, critical: null, resolve: null };
  const { preview, error } = useRulePreview(projectId, fetched, { hours: PREVIEW_HOURS, alertId, debounce: true });
  const [selected, setSelected] = useState<string | null>(null);

  const group = preview?.groups.find((g) => g.group === selected) ?? preview?.groups[0];
  const hasLine = !!group?.points.some((point) => point.value != null);

  return (
    <div className="flex flex-col gap-3">
      <div className="flex h-7 items-center justify-between gap-4 text-xs">
        <span className="font-medium text-secondary-foreground">Last 7 days</span>
        <div className="flex items-center gap-3 text-secondary-foreground">
          {preview && preview.groups.length > 1 && group && (
            <Select value={group.group} onValueChange={setSelected}>
              <SelectTrigger className="h-7 w-44 text-xs">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {preview.groups.map((g) => (
                  <SelectItem key={g.group} value={g.group}>
                    {g.title ?? g.group}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
          {!hasThresholds
            ? "Set a threshold to see how often it fires"
            : preview && (
                <span>
                  Would have fired{" "}
                  <span className="font-medium text-foreground tabular-nums">{times(preview.firedCount)}</span>
                </span>
              )}
        </div>
      </div>
      {hasThresholds && preview && preview.firedCount > NOISY_FIRES_PER_WEEK && (
        <p className="flex gap-2 text-xs text-secondary-foreground">
          <TriangleAlert className="mt-0.5 size-3.5 shrink-0 text-orange-400" />
          More than {NOISY_FIRES_PER_WEEK} times a week is likely to be ignored. Try a longer window or more checks in a
          row.
        </p>
      )}
      {error ? (
        <Placeholder>{error}</Placeholder>
      ) : !preview ? (
        <Skeleton className="h-40 w-full" />
      ) : hasLine && group ? (
        <RuleChart rule={rule} group={group} className="h-40" />
      ) : (
        <Placeholder>
          No {lowerFirst(METRIC_META[rule.metric].label)} in the last 7 days, so there is nothing to plot yet.
        </Placeholder>
      )}
    </div>
  );
}

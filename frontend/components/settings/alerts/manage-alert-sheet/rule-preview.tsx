"use client";

import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useFormContext, useWatch } from "react-hook-form";
import useSWR from "swr";

import TimeSeriesChart from "@/components/charts/time-series-chart";
import { ChartSkeleton } from "@/components/charts/time-series-chart/skeleton";
import { type TimeSeriesDataPoint } from "@/components/charts/time-series-chart/types";
import { useTimeSeriesStatsUrl } from "@/components/charts/time-series-chart/use-time-series-stats-url";
import { ALERT_TYPE } from "@/lib/actions/alerts/types";
import { swrFetcher } from "@/lib/api/fetch-api";

import RangePicker from "./range-picker";
import { type AlertFormValues, CHART_FIELDS, NOISY_EVENTS_PER_DAY, PREVIEW_RANGES, type PreviewRange } from "./types";
import { useElementWidth } from "./use-element-width";
import { usePreviewParams } from "./use-preview-params";

interface RulePreviewProps {
  projectId: string;
  signalId?: string;
  schema: unknown;
}

/** A preset, or a range zoomed into on the chart. */
type Range = PreviewRange | { startDate: string; endDate: string };

/** The rule replayed on a past range: a count, a chart, and a warning when it is noisy. */
export default function RulePreview({ projectId, signalId, schema }: RulePreviewProps) {
  const { control } = useFormContext<AlertFormValues>();
  const [type, skipSimilar] = useWatch({ control, name: ["type", "skipSimilar"] });
  const { filters, additionalParams, severityOnly } = usePreviewParams(schema);
  const [range, setRange] = useState<Range>("7d");
  const [chartRef, width] = useElementWidth();
  const isEvent = type === ALERT_TYPE.SIGNAL_EVENT;
  const preset = typeof range === "string" ? range : null;
  const zoom = typeof range === "string" ? null : range;

  const statsUrl = useTimeSeriesStatsUrl({
    baseUrl: signalId ? `/api/projects/${projectId}/signals/${signalId}/${isEvent ? "events" : "clusters"}/stats` : "",
    chartContainerWidth: width,
    pastHours: preset ? String(PREVIEW_RANGES[preset]) : null,
    startDate: zoom?.startDate ?? null,
    endDate: zoom?.endDate ?? null,
    filters,
    additionalParams,
  });
  const { data, isLoading } = useSWR<{ items: TimeSeriesDataPoint[] }>(
    signalId && statsUrl ? statsUrl : null,
    swrFetcher,
    { keepPreviousData: true }
  );

  const total = (data?.items ?? []).reduce((sum, d) => sum + d.count, 0);
  const noun = isEvent ? "matching event" : "new cluster";
  const perDay = preset ? total / (PREVIEW_RANGES[preset] / 24) : 0;
  const noisy = isEvent && !skipSimilar && perDay > NOISY_EVENTS_PER_DAY;

  return (
    <div className="flex flex-col gap-3">
      <div className="flex h-7 items-center justify-between gap-4 text-xs">
        <RangePicker value={preset} onChange={setRange} />
        {signalId && data && (
          <span className="text-secondary-foreground">
            <span className="font-medium text-foreground tabular-nums">{total}</span> {total === 1 ? noun : `${noun}s`}
          </span>
        )}
      </div>
      {noisy && (
        <p className="flex gap-2 text-xs text-secondary-foreground">
          <TriangleAlert className="mt-0.5 size-3.5 shrink-0 text-orange-400" />
          That is about {Math.round(perDay)} messages a day, which tends to get ignored. Try fewer severities, an output
          filter, or skipping similar events.
        </p>
      )}
      <div ref={chartRef}>
        {!signalId ? (
          <div className="flex h-40 items-center justify-center rounded-md text-xs text-muted-foreground overlay-hover">
            Pick a signal to see how often this would have alerted.
          </div>
        ) : !data && isLoading ? (
          <ChartSkeleton />
        ) : (
          <TimeSeriesChart
            data={data?.items ?? []}
            chartConfig={{ count: { label: isEvent ? "Events" : "New clusters", color: "var(--color-primary)" } }}
            fields={CHART_FIELDS}
            containerWidth={width}
            onZoom={(startDate, endDate) => setRange({ startDate, endDate })}
            showTotal={false}
            className="h-40"
          />
        )}
      </div>
      {severityOnly && (
        <p className="text-xs text-muted-foreground">
          With more than one output filter, the preview applies severity only.
        </p>
      )}
    </div>
  );
}

import { type WebNotification } from "@/lib/actions/notifications";

interface ReportClusterPayload {
  id: string;
  name: string;
  count: number;
  previous_count: number;
}

interface ReportChartBucketPayload {
  label: string;
  value: number;
}

interface SignalReportPayload {
  signal_id: string;
  signal_name: string;
  current_count: number;
  previous_count: number;
  summary?: string;
  /** Missing on reports queued before the email chart existed. */
  buckets?: ReportChartBucketPayload[];
  clusters: ReportClusterPayload[];
}

interface SignalsReportPayload {
  workspace_name: string;
  project_id: string;
  project_name: string;
  title: string;
  period_label: string;
  period_start: string;
  period_end: string;
  signal_event_counts: Record<string, number>;
  /** Missing on reports queued before per-signal data existed. */
  signals?: SignalReportPayload[];
}

interface EventIdentificationPayload {
  project_id: string;
  signal_id: string;
  trace_id: string;
  event_id: string | null;
  event_name: string;
  severity: number;
  extracted_information: Record<string, unknown> | null;
  alert_name: string;
  /** Missing on alerts sent before summaries were added to the payload. */
  summaries?: string[];
}

interface NewClusterPayload {
  project_id: string;
  signal_id: string;
  signal_name: string;
  cluster_id: string;
  cluster_name: string;
  num_signal_events: number;
  alert_name: string;
  first_seen?: string | null;
  last_seen?: string | null;
  reopened?: boolean;
}

export interface NewEventNotification {
  kind: "alert";
  headline: string;
  signalName: string;
  /** Findings in the event beyond the headline's. */
  extraFindings: number;
  traceLink: string;
  severity: number;
}

export interface NewClusterNotification {
  kind: "cluster";
  headline: string;
  signalName: string;
  clusterId: string;
  numEvents: number;
  clusterLink: string;
}

interface ReportCluster {
  id: string;
  name: string;
  count: number;
  previousCount: number;
  link: string;
}

export interface ReportSignal {
  name: string;
  count: number;
  /** Null for legacy reports, which carry only per-signal totals. */
  previousCount: number | null;
  summary: string | null;
  link: string | null;
  buckets: ReportChartBucketPayload[];
  clusters: ReportCluster[];
}

export interface ReportNotification {
  kind: "report";
  title: string;
  projectName: string;
  periodStart: string;
  periodEnd: string;
  eventCount: number;
  /** Null when any signal lacks a previous count (legacy reports). */
  previousEventCount: number | null;
  signals: ReportSignal[];
}

export type FormattedNotification = NewEventNotification | NewClusterNotification | ReportNotification;

// A label may hold one level of brackets, e.g. [see [f4c69b/12]](…).
const MARKDOWN_LINK_RE = /\s*\[(?:[^[\]]|\[[^\]]*\])+\]\([^)]+\)/g;

const wordCount = (text: string) => text.trim().split(/\s+/).length;

// Fallback headline for alerts without summaries: the first sentence of the first prose field.
// Fields follow the signal's output schema, which often starts with a short one like
// `category: "api_error"`: take the first field of 5+ words, else the longest.
// Citation links are noise in a headline.
const firstSentence = (fields: Record<string, unknown> | null): string | null => {
  const texts = Object.values(fields ?? {}).filter((v): v is string => typeof v === "string" && v.trim() !== "");
  const text =
    texts.find((t) => wordCount(t) >= 5) ??
    texts.reduce<string | null>((a, t) => (a && a.length >= t.length ? a : t), null);
  if (!text) return null;
  const plain = text.replace(MARKDOWN_LINK_RE, "").trim();
  return plain.match(/^.+?[.!?](?=\s|$)/)?.[0] ?? plain;
};

const formatNewClusterPayload = (cluster: NewClusterPayload): NewClusterNotification => ({
  kind: "cluster",
  headline: `${cluster.reopened ? "Reopened cluster" : "New cluster"}: ${cluster.cluster_name}`,
  signalName: cluster.signal_name,
  clusterId: cluster.cluster_id,
  numEvents: cluster.num_signal_events,
  clusterLink: `/project/${cluster.project_id}/signals/${cluster.signal_id}?clusterId=${cluster.cluster_id}`,
});

const formatAlertNotification = (notification: WebNotification): FormattedNotification | null => {
  try {
    const payload: { EventIdentification?: EventIdentificationPayload; NewCluster?: NewClusterPayload } = JSON.parse(
      notification.payload
    );

    if (payload.NewCluster) {
      return formatNewClusterPayload(payload.NewCluster);
    }

    const event = payload.EventIdentification;
    if (!event) return null;

    // Do not show notification if severity is not specified (historical data)
    if (event.severity == null) return null;

    const summaries = (event.summaries ?? []).filter((s) => s.trim() !== "");

    return {
      kind: "alert",
      headline: summaries[0] ?? firstSentence(event.extracted_information) ?? event.event_name,
      signalName: event.event_name,
      extraFindings: Math.max(0, summaries.length - 1),
      traceLink: `/project/${event.project_id}/traces/${event.trace_id}?chat=true`,
      severity: event.severity,
    };
  } catch {
    return null;
  }
};

const clusterChangeScore = (c: ReportClusterPayload) =>
  Math.abs((c.count - c.previous_count) / Math.sqrt(c.count + c.previous_count));

// Mirrors `SignalReportData::notable_clusters` in app-server/src/reports/report_data.rs so the
// panel lists the same clusters as the email and Slack reports.
const notableClusters = (clusters: ReportClusterPayload[]): ReportClusterPayload[] =>
  clusters
    .filter((c) => c.count + c.previous_count >= 5)
    .sort((a, b) => {
      const aNew = a.previous_count === 0;
      const bNew = b.previous_count === 0;
      if (aNew !== bNew) return aNew ? 1 : -1;
      return clusterChangeScore(b) - clusterChangeScore(a);
    })
    .slice(0, 5);

const formatReportSignals = (report: SignalsReportPayload): ReportSignal[] => {
  if (!report.signals?.length) {
    return Object.entries(report.signal_event_counts)
      .map(([name, count]) => ({
        name,
        count,
        previousCount: null,
        summary: null,
        link: null,
        buckets: [],
        clusters: [],
      }))
      .sort((a, b) => b.count - a.count);
  }

  return [...report.signals]
    .sort((a, b) => b.current_count - a.current_count)
    .map((signal) => {
      const signalLink = `/project/${report.project_id}/signals/${signal.signal_id}`;
      return {
        name: signal.signal_name,
        count: signal.current_count,
        previousCount: signal.previous_count,
        summary: signal.summary || `${signal.current_count} events were detected during this period.`,
        link: signalLink,
        buckets: signal.buckets ?? [],
        clusters: notableClusters(signal.clusters ?? []).map((c) => ({
          id: c.id,
          name: c.name,
          count: c.count,
          previousCount: c.previous_count,
          link: `${signalLink}?clusterId=${c.id}`,
        })),
      };
    });
};

const formatReportNotification = (notification: WebNotification): FormattedNotification | null => {
  try {
    const payload: { SignalsReport: SignalsReportPayload } = JSON.parse(notification.payload);
    const report = payload.SignalsReport;
    if (!report) {
      return null;
    }

    const periodStartMs = new Date(report.period_start).getTime();
    const periodEndMs = new Date(report.period_end).getTime();

    // Hide weekly-style rollups to avoid duplicating info already shown by daily reports.
    if (!Number.isNaN(periodStartMs) && !Number.isNaN(periodEndMs)) {
      const periodDays = (periodEndMs - periodStartMs) / (1000 * 60 * 60 * 24);
      if (periodDays > 3) {
        return null;
      }
    }

    const signals = formatReportSignals(report);
    const previousCounts = signals.map((s) => s.previousCount);

    const titlePrefix = (() => {
      if (Number.isNaN(periodStartMs) || Number.isNaN(periodEndMs)) {
        return "Events";
      }
      const diffDays = Math.max(1, Math.round((periodEndMs - periodStartMs) / (1000 * 60 * 60 * 24)));
      if (diffDays === 1) return "Daily";
      return `${diffDays}-day`;
    })();

    return {
      kind: "report",
      title: `${titlePrefix} summary`,
      projectName: report.project_name,
      periodStart: report.period_start,
      periodEnd: report.period_end,
      eventCount: Object.values(report.signal_event_counts).reduce((a, b) => a + b, 0),
      previousEventCount: previousCounts.every((c) => c !== null)
        ? previousCounts.reduce<number>((a, b) => a + (b ?? 0), 0)
        : null,
      signals,
    };
  } catch {
    return null;
  }
};

export const formatNotification = (notification: WebNotification): FormattedNotification | null => {
  if (notification.definitionType === "ALERT") {
    return formatAlertNotification(notification);
  }
  if (notification.definitionType === "REPORT") {
    return formatReportNotification(notification);
  }
  return null;
};

/** A report with no events in the period: hidden from the list, counted under its day header. */
export const isQuietReport = (formatted: FormattedNotification) =>
  formatted.kind === "report" && formatted.eventCount === 0;

export type DayGroup = "Today" | "Yesterday" | "Earlier";

export const dayGroup = (createdAt: string, now = new Date()): DayGroup => {
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const t = new Date(createdAt).getTime();
  if (t >= startOfToday) return "Today";
  if (t >= startOfToday - 24 * 60 * 60 * 1000) return "Yesterday";
  return "Earlier";
};

import { cheapestPlan, count, graduated, usd, type Usage, type Vendor } from "../types";

const PRICING = { label: "pricing page", url: "https://posthog.com/pricing" };
const OTEL_DOC = {
  label: "OpenTelemetry docs",
  url: "https://posthog.com/docs/ai-observability/installation/opentelemetry",
};
const RETENTION_DOC = { label: "data retention", url: "https://posthog.com/docs/ai-observability/data-retention" };
const BILLING_DOC = { label: "billing FAQ", url: "https://posthog.com/docs/billing/common-questions" };

const FREE_EVENTS = 100_000;
const EVENT_BANDS = [
  { upTo: FREE_EVENTS, rate: 0 },
  { upTo: 150_000, rate: 0.00035 },
  { upTo: 250_000, rate: 0.000175 },
  { upTo: 500_000, rate: 0.0001 },
  { upTo: 1_000_000, rate: 0.00008 },
  { upTo: 10_000_000, rate: 0.00007 },
  { upTo: 50_000_000, rate: 0.000065 },
  { upTo: Infinity, rate: 0.00006 },
];
// Full inputs and outputs ($ai_input, $ai_output) are kept 30 days on every plan.
const PAYLOAD_DAYS = 30;

/** Agent-framework and OpenTelemetry instrumentation: $ai_trace + agent $ai_span + one event per LLM and tool call. */
export const posthogEventsPerTrace = (u: Usage) => 2 + u.llmCallsPerTrace + u.toolCallsPerTrace;

export const posthog: Vendor = {
  id: "posthog",
  name: "PostHog",
  billingUnit: "Events",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    { text: "Events per run = $ai_trace + agent span + 1 per LLM call + 1 per tool call", source: OTEL_DOC },
    { text: "Free: 100K events, then dropped", source: BILLING_DOC },
    { text: "Pay-as-you-go: $0.00035 per event after 100K, falling to $0.00006 above 50M", source: PRICING },
    { text: "Full inputs and outputs kept 30 days on every plan", source: RETENTION_DOC },
  ],
  estimate: (usage) => {
    const events = usage.tracesPerMonth * posthogEventsPerTrace(usage);
    const cost = graduated(events, EVENT_BANDS);
    const breakdown = [
      `${count(events)} events / ${count(FREE_EVENTS)} free`,
      ...(cost > 0 ? [`${usd(cost)} graduated event charges`] : []),
    ];
    return cheapestPlan(
      [
        { plan: "Free", usd: events <= FREE_EVENTS ? 0 : null, breakdown, retentionDays: PAYLOAD_DAYS },
        { plan: "Pay-as-you-go", usd: cost, breakdown, retentionDays: PAYLOAD_DAYS },
      ],
      usage.retentionDays
    );
  },
};

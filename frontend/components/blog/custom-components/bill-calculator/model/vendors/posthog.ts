import { count, graduated, usd, type Vendor } from "../types";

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

export const posthog: Vendor = {
  id: "posthog",
  name: "PostHog",
  billingUnit: "Events",
  sourceUrl: "https://posthog.com/pricing",
  checkedOn: "2026-12-16",
  pricingNote:
    "AI Observability, one event per span. Full inputs and outputs are kept for 30 days. Separate $ai_trace events would add to the count.",
  estimate: (usage) => {
    const events = usage.spansPerMonth;
    const cost = graduated(events, EVENT_BANDS);
    return {
      plan: events <= FREE_EVENTS ? "Free" : "Pay-as-you-go",
      monthlyUsd: cost,
      breakdown: [
        `${count(events)} events / ${count(FREE_EVENTS)} free`,
        ...(cost > 0 ? [`${usd(cost)} graduated event charges`] : []),
      ],
    };
  },
};

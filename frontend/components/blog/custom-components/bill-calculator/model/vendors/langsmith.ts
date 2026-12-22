import { cheapestPlan, count, type PlanQuote, usd, type Vendor } from "../types";

const PRICING = { label: "pricing page", url: "https://www.langchain.com/pricing" };
const BILLING_DOC = { label: "usage and billing", url: "https://docs.langchain.com/langsmith/usage-and-billing" };

// 1 LSU = $1. Base traces keep 14 days; the extended upgrade keeps 180.
const BASE_TRACE_USD = 0.005;
const EXTENDED_UPGRADE_USD = 0.0025;
const BASE_DAYS = 14;
const EXTENDED_DAYS = 180;
const SEAT_USD = 39;

/** Retention past 14 days needs every trace on the extended tier (a workspace default on Plus). */
const plan = (name: string, seatsUsd: number, included: number, traces: number, retentionDays: number): PlanQuote => {
  const extended = retentionDays > BASE_DAYS;
  const base = Math.max(0, traces - included) * BASE_TRACE_USD;
  const upgrade = extended ? traces * EXTENDED_UPGRADE_USD : 0;
  return {
    plan: name,
    usd: seatsUsd + base + upgrade,
    retentionDays: extended ? EXTENDED_DAYS : BASE_DAYS,
    breakdown: [
      seatsUsd > 0 ? `${seatsUsd / SEAT_USD} × ${usd(SEAT_USD)} seats` : "1 seat, free",
      `${count(traces)} traces / ${count(included)} included`,
      ...(base > 0 ? [`${usd(base)} base traces`] : []),
      ...(extended ? [`${usd(upgrade)} extended retention (180 days)`] : []),
    ],
  };
};

export const langsmith: Vendor = {
  id: "langsmith",
  name: "LangSmith",
  billingUnit: "Traces + seats",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    { text: "1 base trace per run, whatever it contains", source: BILLING_DOC },
    { text: "Developer: 1 seat, 5K traces, then $5 per 1K", source: PRICING },
    { text: "Plus: $39 per seat, 10K traces per org, then $5 per 1K", source: PRICING },
    { text: "Base traces keep 14 days; extended (180 days) adds $2.50 per 1K", source: PRICING },
    { text: "The extended upgrade applies to every trace, included ones too", source: "assumption" },
  ],
  estimate: (usage) => {
    const t = usage.tracesPerMonth;
    const r = usage.retentionDays;
    const quotes = [plan("Plus", usage.teamSize * SEAT_USD, 10_000, t, r)];
    if (usage.teamSize <= 1) quotes.push(plan("Developer", 0, 5_000, t, r));
    return cheapestPlan(quotes, r);
  },
};

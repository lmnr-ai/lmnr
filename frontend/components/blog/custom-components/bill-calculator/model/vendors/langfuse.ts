import { cheapestPlan, count, graduated, type PlanQuote, usd, type Usage, type Vendor } from "../types";

const PRICING = { label: "pricing page", url: "https://langfuse.com/pricing" };
const UNITS_DOC = { label: "billable units", url: "https://langfuse.com/docs/administration/billable-units" };
const SDK_DOC = { label: "instrumentation docs", url: "https://langfuse.com/docs/observability/sdk/instrumentation" };

const INCLUDED_UNITS = 100_000;
// Per unit, from the published per-100k rates; the same on Core, Pro and Enterprise.
const OVERAGE_BANDS = [
  { upTo: INCLUDED_UNITS, rate: 0 },
  { upTo: 1_000_000, rate: 8 / 100_000 },
  { upTo: 10_000_000, rate: 7 / 100_000 },
  { upTo: 50_000_000, rate: 6.5 / 100_000 },
  { upTo: Infinity, rate: 6 / 100_000 },
];

/** Trace + root observation + one generation per LLM call + one observation per tool call. */
export const langfuseUnitsPerTrace = (u: Usage) => 2 + u.llmCallsPerTrace + u.toolCallsPerTrace + u.scoresPerTrace;

const paid = (plan: string, base: number, units: number, retentionDays: number): PlanQuote => {
  const overage = graduated(units, OVERAGE_BANDS);
  return {
    plan,
    usd: base + overage,
    retentionDays,
    breakdown: [
      `${usd(base)} base`,
      `${count(units)} units / ${count(INCLUDED_UNITS)} included`,
      ...(overage > 0 ? [`${usd(overage)} overage`] : []),
    ],
  };
};

export const langfuse: Vendor = {
  id: "langfuse",
  name: "Langfuse",
  billingUnit: "Units: traces + observations + scores",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    { text: "Units = traces + observations + scores", source: UNITS_DOC },
    { text: "Observations per run = root span + 1 generation per LLM call + 1 per tool call", source: SDK_DOC },
    { text: "Hobby: 50K units, 2 users, 30 days, no overage", source: PRICING },
    { text: "Core: $29, 100K units, 90 days", source: PRICING },
    { text: "Pro: $199, 100K units, 3 years", source: PRICING },
    { text: "Overage per 100K units: $8 to 1M, $7 to 10M, $6.50 to 50M, $6 after", source: PRICING },
    { text: "Extra observations from agent frameworks and Langfuse features are not counted", source: "assumption" },
  ],
  estimate: (usage) => {
    const units = usage.tracesPerMonth * langfuseUnitsPerTrace(usage);
    return cheapestPlan(
      [
        {
          plan: "Hobby",
          usd: units <= 50_000 && usage.teamSize <= 2 ? 0 : null,
          retentionDays: 30,
          breakdown: [`${count(units)} units / 50K included`, "Up to 2 users"],
        },
        paid("Core", 29, units, 90),
        paid("Pro", 199, units, 3 * 365),
      ],
      usage.retentionDays
    );
  },
};

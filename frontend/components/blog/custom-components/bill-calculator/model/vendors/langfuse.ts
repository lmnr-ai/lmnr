import { cheapestPlan, count, graduated, type PlanQuote, usd, type Vendor } from "../types";

const INCLUDED_UNITS = 100_000;
// Per unit, from the published per-100k rates; the same on Core, Pro and Enterprise.
const OVERAGE_BANDS = [
  { upTo: INCLUDED_UNITS, rate: 0 },
  { upTo: 1_000_000, rate: 8 / 100_000 },
  { upTo: 10_000_000, rate: 7 / 100_000 },
  { upTo: 50_000_000, rate: 6.5 / 100_000 },
  { upTo: Infinity, rate: 6 / 100_000 },
];

const paid = (plan: string, base: number, units: number): PlanQuote => {
  const overage = graduated(units, OVERAGE_BANDS);
  return {
    plan,
    usd: base + overage,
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
  sourceUrl: "https://langfuse.com/pricing",
  checkedOn: "2026-12-16",
  pricingNote:
    "One unit per trace, span and score. Units created by Langfuse features (LLM-as-a-judge, experiments, Topics facets) are not modeled.",
  estimate: (usage) => {
    const units = usage.tracesPerMonth + usage.spansPerMonth + usage.scoresPerMonth;
    const hobbyFits = units <= 50_000 && usage.teamSize <= 2;
    return cheapestPlan([
      {
        plan: "Hobby",
        usd: hobbyFits ? 0 : null,
        breakdown: [`${count(units)} units / 50K included`, "Up to 2 users"],
      },
      paid("Core", 29, units),
      paid("Pro", 199, units),
    ]);
  },
};

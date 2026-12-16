import { cheapestPlan, count, gb, type PlanQuote, usd, type Vendor } from "../types";
import { type Usage } from "../usage";

interface Plan {
  name: string;
  base: number;
  includedGB: number;
  perGB: number;
  includedScores: number;
  perThousandScores: number;
}

const PLANS: Plan[] = [
  { name: "Starter", base: 0, includedGB: 1, perGB: 4, includedScores: 10_000, perThousandScores: 2.5 },
  { name: "Pro", base: 249, includedGB: 5, perGB: 3, includedScores: 50_000, perThousandScores: 1.5 },
];

const quote = (p: Plan, usage: Usage): PlanQuote => {
  const data = Math.max(0, usage.loggedGBPerMonth - p.includedGB) * p.perGB;
  const scores = (Math.max(0, usage.scoresPerMonth - p.includedScores) / 1_000) * p.perThousandScores;
  const breakdown = [`${usd(p.base)} base`, `${gb(usage.loggedGBPerMonth)} processed / ${p.includedGB} GB included`];
  if (data > 0) breakdown.push(`${usd(data)} data overage`);
  if (usage.scoresPerMonth > 0) breakdown.push(`${count(usage.scoresPerMonth)} scores, ${usd(scores)} overage`);
  return { plan: p.name, usd: p.base + data + scores, breakdown };
};

export const braintrust: Vendor = {
  id: "braintrust",
  name: "Braintrust",
  billingUnit: "GB processed + scores",
  sourceUrl: "https://www.braintrust.dev/pricing",
  checkedOn: "2026-12-16",
  pricingNote:
    "Processed data is measured at ingestion, re-sent history included, using the logged-bytes-per-token setting. AI credits are not modeled.",
  estimate: (usage) => cheapestPlan(PLANS.map((p) => quote(p, usage))),
};

import { cheapestPlan, count, gb, type PlanQuote, usd, type Usage, type Vendor } from "../types";

const PRICING = { label: "pricing page", url: "https://www.braintrust.dev/pricing" };
const CALCULATOR = { label: "pricing page calculator", url: "https://www.braintrust.dev/pricing" };
const LIMITS_DOC = { label: "plans and limits", url: "https://docs.braintrust.dev/plans-and-limits" };
const RETENTION_DOC = { label: "retention", url: "https://docs.braintrust.dev/admin/data-management/retention" };

// Braintrust's own calculator: "4 bytes per token and an overhead of 3x",
// divided by 2^30 and shown as GB.
const BYTES_PER_TOKEN = 4 * 3;
const GB_DIVISOR = 2 ** 30;

export const braintrustGB = (u: Usage) => (u.tracesPerMonth * u.tokensPerRun * BYTES_PER_TOKEN) / GB_DIVISOR;

/** Pro keeps 30 days; each extra 30 days of the month's processed GB costs $0.50/GB. */
const proExtensionUsd = (processedGB: number, retentionDays: number) =>
  Math.ceil(Math.max(0, retentionDays - 30) / 30) * processedGB * 0.5;

interface Plan {
  name: string;
  base: number;
  includedGB: number;
  perGB: number;
  includedScores: number;
  perThousandScores: number;
  maxRetentionDays: number;
}

const PLANS: Plan[] = [
  {
    name: "Starter",
    base: 0,
    includedGB: 1,
    perGB: 4,
    includedScores: 10_000,
    perThousandScores: 2.5,
    maxRetentionDays: 14,
  },
  {
    name: "Pro",
    base: 249,
    includedGB: 5,
    perGB: 3,
    includedScores: 50_000,
    perThousandScores: 1.5,
    maxRetentionDays: 180,
  },
];

const quote = (p: Plan, u: Usage): PlanQuote => {
  const processed = braintrustGB(u);
  const scores = u.tracesPerMonth * u.scoresPerTrace;
  const data = Math.max(0, processed - p.includedGB) * p.perGB;
  const scoreCost = (Math.max(0, scores - p.includedScores) / 1_000) * p.perThousandScores;
  const keepDays = Math.min(p.maxRetentionDays, Math.max(u.retentionDays, p.name === "Pro" ? 30 : 14));
  const extension = p.name === "Pro" ? proExtensionUsd(processed, keepDays) : 0;
  const breakdown = [`${usd(p.base)} base`, `${gb(processed)} processed / ${p.includedGB} GB included`];
  if (data > 0) breakdown.push(`${usd(data)} data overage`);
  if (scores > 0) breakdown.push(`${count(scores)} scores, ${usd(scoreCost)} overage`);
  if (extension > 0) breakdown.push(`${usd(extension)} retention to ${keepDays} days`);
  return { plan: p.name, usd: p.base + data + scoreCost + extension, breakdown, retentionDays: keepDays };
};

export const braintrust: Vendor = {
  id: "braintrust",
  name: "Braintrust",
  billingUnit: "GB processed + scores",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    {
      text: "12 bytes per LLM token (4 bytes × 3 overhead), per GiB: ≈11.2 bytes per token in decimal GB",
      source: CALCULATOR,
    },
    {
      text: "Processed data is every record's inputs, outputs and metadata, so re-sent history counts again",
      source: LIMITS_DOC,
    },
    { text: "Starter: 1 GB then $4/GB, 10K scores then $2.50 per 1K, 14 days", source: PRICING },
    { text: "Pro: $249, 5 GB then $3/GB, 50K scores then $1.50 per 1K, 30 days", source: PRICING },
    { text: "Pro retention to 180 days: $0.50 per processed GB per extra 30 days", source: RETENTION_DOC },
  ],
  estimate: (usage) =>
    cheapestPlan(
      PLANS.map((p) => quote(p, usage)),
      usage.retentionDays
    ),
};

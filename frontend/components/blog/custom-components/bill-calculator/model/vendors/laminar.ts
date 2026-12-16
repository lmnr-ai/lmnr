import { estimateLaminar, type TierEstimate } from "@/components/landing/pricing/tier-estimate";
import { TIER_RETENTION } from "@/lib/billing/retention";
import { type Tier, TIERS } from "@/lib/billing/tiers";

import { cheapestPlan, count, type PlanQuote, usd, type Vendor } from "../types";

const SELF_SERVE: Tier[] = ["free", "hobby", "pro"];
const PRICING = { label: "pricing page", url: "https://laminar.sh/pricing" };

const quote = (tier: Tier, e: TierEstimate, teamSize: number, signalRuns: number): PlanQuote => {
  const fitsTeam = TIERS[tier].seats === "Unlimited" || teamSize <= Number(TIERS[tier].seats);
  const data = e.data.detail ? `${e.data.detail} data (${e.data.charge.toLowerCase()})` : e.data.charge;
  const breakdown = [`${e.base} base`, data];
  if (signalRuns > 0) breakdown.push(`${count(signalRuns)} Signal runs (${e.signals.charge.toLowerCase()})`);
  return {
    plan: e.name,
    usd: e.available && fitsTeam ? e.totalUsd : null,
    breakdown,
    retentionDays: TIER_RETENTION[tier].windowDays ?? 0,
  };
};

// Per-plan totals come from the pricing page calculator's own code. The article
// picks the cheapest plan that meets the team and retention requirements, and
// switches to Enterprise exactly where the pricing page does.
export const laminar: Vendor = {
  id: "laminar",
  name: "Laminar",
  billingUnit: "GB stored after deduplication",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    {
      text: "Stored bytes per run from the pricing page calculator's model; re-sent history is stored once per trace",
      source: PRICING,
    },
    { text: "Free: 1 GB, 1 seat, 7 days, stops at the cap", source: PRICING },
    { text: "Pro: $30, 3 GB, then $2/GB, 3 months", source: PRICING },
    { text: "Scale: $250, 100 GB, then $1/GB, $50 Signals, 1 year", source: PRICING },
    { text: "Signals: approximate cost per Signal run by trace size", source: PRICING },
  ],
  estimate: (usage, inputs) => {
    const { tiers, recommended } = estimateLaminar(
      usage.tracesPerMonth,
      usage.tokensPerRun,
      inputs.signalCoveragePct,
      inputs.signalsPerTrace
    );
    const signalRuns = usage.tracesPerMonth * (inputs.signalCoveragePct / 100) * inputs.signalsPerTrace;
    if (recommended === "enterprise") {
      return {
        plan: "Enterprise",
        monthlyUsd: null,
        listUsd: tiers.pro.totalUsd,
        breakdown: [`${tiers.pro.name} list price would be ${usd(tiers.pro.totalUsd)}/mo`],
        cta: "book_demo",
      };
    }
    return cheapestPlan(
      SELF_SERVE.map((t) => quote(t, tiers[t], usage.teamSize, signalRuns)),
      usage.retentionDays
    );
  },
};

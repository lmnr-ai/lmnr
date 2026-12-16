import { estimateLaminar, type TierEstimate } from "@/components/landing/pricing/tier-estimate";
import { type Tier, TIERS } from "@/lib/billing/tiers";

import { cheapestPlan, count, type PlanQuote, usd, type Vendor } from "../types";

const SELF_SERVE: Tier[] = ["free", "hobby", "pro"];

const quote = (tier: Tier, e: TierEstimate, teamSize: number, signalRuns: number): PlanQuote => {
  const fitsTeam = TIERS[tier].seats === "Unlimited" || teamSize <= Number(TIERS[tier].seats);
  const data = e.data.detail ? `${e.data.detail} data (${e.data.charge.toLowerCase()})` : e.data.charge;
  const breakdown = [`${e.base} base`, data];
  if (signalRuns > 0) breakdown.push(`${count(signalRuns)} Signal runs (${e.signals.charge.toLowerCase()})`);
  return { plan: e.name, usd: e.available && fitsTeam ? e.totalUsd : null, breakdown };
};

// Per-plan totals come from the pricing page calculator's own code. The article
// picks the cheapest plan that seats the team, and switches to Enterprise exactly
// where the pricing page does.
export const laminar: Vendor = {
  id: "laminar",
  name: "Laminar",
  billingUnit: "GB stored after deduplication",
  sourceUrl: "https://laminar.sh/pricing",
  checkedOn: "2026-12-16",
  pricingNote:
    "Same storage and Signals model as the pricing page calculator. Billed bytes follow unique content per trace, so re-sent history is stored once.",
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
    return cheapestPlan(SELF_SERVE.map((t) => quote(t, tiers[t], usage.teamSize, signalRuns)));
  },
};

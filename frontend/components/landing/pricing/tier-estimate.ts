import { type Tier, tierIncludesSignals, TIERS } from "@/lib/billing/tiers";

import { estimateSignalCostUsd } from "./signal-cost-estimate";
import { estimateDataGB } from "./storage-estimate";

// Shared by the pricing page calculator and the article bill calculator, so a
// Laminar estimate is the same number wherever it is shown.

const PRO_DATA_THRESHOLD_GB = 30;
// Once the estimated Hobby bill clears this, Pro is the cheaper/safer pick.
const HOBBY_TO_PRO_BILL_THRESHOLD_USD = 100;
// Enterprise is a bill-size question, not a usage question: whatever the mix of
// data and Signals, once the best self-serve tier bills more than this it is
// cheaper to be quoted.
export const ENTERPRISE_BILL_THRESHOLD_USD = 2500;

/** One metered line of one tier's column: what the bill picks up, and the
 *  usage that produced it. */
export interface UsageCell {
  /** "$5.00", "Included", "Not included", "Not available", or "Custom". */
  charge: string;
  /** "1.1 GB / 3 GB". Absent on Enterprise, which has no numbers to show. */
  detail?: string;
}

/** Everything a column renders is pre-formatted here, so the table itself holds
 *  no branches. `totalUsd` picks the recommended column and is never shown. */
export interface TierEstimate {
  name: string;
  base: string;
  data: UsageCell;
  signals: UsageCell;
  total: string;
  totalUsd: number;
  /** False once usage passes an allowance the tier has no overage rate for —
   *  Free simply stops, it does not bill. This is the whole reason the table
   *  shows four columns instead of one: it puts the ceiling on screen. */
  available: boolean;
}

export interface LaminarEstimate {
  dataGB: number;
  signalCostUsd: number;
  tiers: Record<Tier, TierEstimate>;
  recommended: Tier;
}

/** A line costs nothing until usage passes its monthly allowance; past it,
 *  the charge IS the difference. */
const usageCell = (used: string, included: string, over: number, overageRate: number): UsageCell => {
  const detail = `${used} / ${included}`;
  if (over > 0 && overageRate === 0) return { charge: "Not available", detail };
  const cost = over * overageRate;
  return { charge: cost > 0 ? `$${formatDollars(cost)}` : "Included", detail };
};

const signalUsageCell = (costUsd: number, overUsd: number, includedUsd: number, available: boolean): UsageCell => {
  if (!available) return { charge: "Not included" };
  const detail = includedUsd > 0 ? `$${formatDollars(costUsd)} / $${formatDollars(includedUsd)}` : undefined;
  return { charge: overUsd > 0 ? `$${formatDollars(overUsd)}` : "Included", detail };
};

const CUSTOM_CELL: UsageCell = { charge: "Custom" };

const buildEstimate = (tier: Tier, dataGB: number, signalCostUsd: number): TierEstimate => {
  const t = TIERS[tier];

  // Enterprise is quoted, not computed. A null base price is the only thing
  // that distinguishes it, so it needs no separate component.
  if (t.basePriceMonthly === null) {
    return {
      name: t.name,
      base: "Custom",
      data: CUSTOM_CELL,
      signals: CUSTOM_CELL,
      total: "Custom",
      totalUsd: 0,
      available: true,
    };
  }

  const dataOver = Math.max(0, dataGB - t.includedBytesGB);
  const signalsIncluded = tierIncludesSignals(tier);
  const signalOver = signalsIncluded ? Math.max(0, signalCostUsd - t.includedSignalCostUsd) : 0;

  const data = usageCell(formatDataSize(dataGB), formatDataSize(t.includedBytesGB), dataOver, t.dataOverageRatePerGB);
  const signals = signalUsageCell(signalCostUsd, signalOver, t.includedSignalCostUsd, signalsIncluded);

  const totalUsd = t.basePriceMonthly + dataOver * t.dataOverageRatePerGB + signalOver;
  const available = data.charge !== "Not available" && (signalsIncluded || signalCostUsd === 0);

  return {
    name: t.name,
    base: `$${formatDollars(t.basePriceMonthly)}`,
    data,
    signals,
    total: available ? `$${formatDollars(totalUsd)}` : "Not available",
    totalUsd,
    available,
  };
};

export const formatDollars = (n: number): string =>
  n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });

export const formatDataSize = (gb: number): string => {
  if (gb >= 1000) {
    const tb = gb / 1000;
    return `${tb % 1 === 0 ? tb.toFixed(0) : tb.toFixed(1)} TB`;
  }
  if (gb < 1) return `${gb.toFixed(1)} GB`;
  if (gb % 1 === 0) return `${gb.toFixed(0)} GB`;
  return `${gb.toFixed(1)} GB`;
};

const recommendTier = (dataGB: number, estimates: Record<Tier, TierEstimate>): Tier => {
  if (estimates.free.available) return "free";
  const paid =
    dataGB >= PRO_DATA_THRESHOLD_GB ||
    estimates.hobby.totalUsd > HOBBY_TO_PRO_BILL_THRESHOLD_USD ||
    estimates.pro.totalUsd < estimates.hobby.totalUsd
      ? "pro"
      : "hobby";
  // Judged on the tier the reader would otherwise land on, so the threshold
  // means "your bill", not "some tier's bill".
  return estimates[paid].totalUsd > ENTERPRISE_BILL_THRESHOLD_USD ? "enterprise" : paid;
};

/** `signalsPerRun`: each Signal that analyzes a run is a separate Signal run. */
export const estimateLaminar = (
  runs: number,
  tokensPerRun: number,
  signalCoveragePct: number,
  signalsPerRun = 1
): LaminarEstimate => {
  const dataGB = estimateDataGB(runs, tokensPerRun);
  // The landing estimate uses one provisional price across self-serve tiers;
  // actual billing metering remains tier-specific and unchanged.
  const signalCostUsd = estimateSignalCostUsd(runs * signalsPerRun, tokensPerRun, signalCoveragePct);
  const tiers: Record<Tier, TierEstimate> = {
    free: buildEstimate("free", dataGB, signalCostUsd),
    hobby: buildEstimate("hobby", dataGB, signalCostUsd),
    pro: buildEstimate("pro", dataGB, signalCostUsd),
    enterprise: buildEstimate("enterprise", dataGB, 0),
  };
  return { dataGB, signalCostUsd, tiers, recommended: recommendTier(dataGB, tiers) };
};

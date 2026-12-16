import { cheapestPlan, count, usd, type Vendor } from "../types";

// 0.005 LSU per base trace (14-day retention), 1 LSU = $1. Same rate on Developer and Plus.
const PER_BASE_TRACE_USD = 0.005;
const SEAT_USD = 39;

const traceCharge = (traces: number, included: number) => Math.max(0, traces - included) * PER_BASE_TRACE_USD;

export const langsmith: Vendor = {
  id: "langsmith",
  name: "LangSmith",
  billingUnit: "Traces + seats",
  sourceUrl: "https://www.langchain.com/pricing",
  checkedOn: "2026-12-16",
  pricingNote:
    "One base trace per run, $5 per 1K after the allowance (14-day retention). Extended 180-day retention adds $2.50 per 1K traces and is not included.",
  estimate: (usage) => {
    const traces = usage.tracesPerMonth;
    const devOverage = traceCharge(traces, 5_000);
    const seats = usage.teamSize * SEAT_USD;
    const plusOverage = traceCharge(traces, 10_000);
    return cheapestPlan([
      {
        plan: "Developer",
        usd: usage.teamSize <= 1 ? devOverage : null,
        breakdown: [
          "1 seat, free",
          `${count(traces)} traces / 5K included`,
          ...(devOverage > 0 ? [`${usd(devOverage)} overage`] : []),
        ],
      },
      {
        plan: "Plus",
        usd: seats + plusOverage,
        breakdown: [
          `${usage.teamSize} × ${usd(SEAT_USD)} seats`,
          `${count(traces)} traces / 10K included`,
          ...(plusOverage > 0 ? [`${usd(plusOverage)} overage`] : []),
        ],
      },
    ]);
  },
};

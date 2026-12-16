import { cheapestPlan, count, gb, usd, type Vendor } from "../types";

// Pro overage appears only in the pricing page's tooltips.
const PRO = { base: 50, spans: 50_000, gb: 10, perSpan: 0.0008, perGB: 3 };

export const arize: Vendor = {
  id: "arize",
  name: "Arize AX",
  billingUnit: "Spans + GB ingested",
  sourceUrl: "https://arize.com/pricing/",
  checkedOn: "2026-12-16",
  pricingNote:
    "One span per LLM or tool call. Pro overage ($0.0008 per span, $3/GB) is listed in pricing page tooltips.",
  estimate: (usage) => {
    const spans = usage.spansPerMonth;
    const ingestedGB = usage.loggedGBPerMonth;
    const spanOverage = Math.max(0, spans - PRO.spans) * PRO.perSpan;
    const gbOverage = Math.max(0, ingestedGB - PRO.gb) * PRO.perGB;
    return cheapestPlan([
      {
        plan: "Free",
        usd: spans <= 25_000 && ingestedGB <= 1 ? 0 : null,
        breakdown: [`${count(spans)} spans / 25K included`, `${gb(ingestedGB)} / 1 GB included`],
      },
      {
        plan: "Pro",
        usd: PRO.base + spanOverage + gbOverage,
        breakdown: [
          `${usd(PRO.base)} base`,
          `${count(spans)} spans / 50K included` + (spanOverage > 0 ? `, ${usd(spanOverage)} overage` : ""),
          `${gb(ingestedGB)} / 10 GB included` + (gbOverage > 0 ? `, ${usd(gbOverage)} overage` : ""),
        ],
      },
    ]);
  },
};

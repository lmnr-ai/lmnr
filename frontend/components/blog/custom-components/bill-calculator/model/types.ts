import { type BillInputs, type Usage } from "./usage";

export type VendorId = "laminar" | "langfuse" | "langsmith" | "braintrust" | "posthog" | "arize";

export interface VendorEstimate {
  plan: string;
  /** Null once usage is past every self-serve plan: shown as "Custom pricing". */
  monthlyUsd: number | null;
  /** Short lines explaining how the total adds up. */
  breakdown: string[];
  /** Self-serve list price where the vendor would quote instead; ranks the row. */
  listUsd?: number;
  /** Laminar only, once its estimate clears the Enterprise threshold. */
  cta?: "book_demo";
}

export interface Vendor {
  id: VendorId;
  name: string;
  /** How the vendor meters usage, in the reader's words. */
  billingUnit: string;
  sourceUrl: string;
  /** ISO date the public pricing was last checked against `sourceUrl`. */
  checkedOn: string;
  /** What the model counts and leaves out, shown with the assumptions. */
  pricingNote: string;
  estimate: (usage: Usage, inputs: BillInputs) => VendorEstimate;
}

/** A plan's monthly cost for this usage, or null when the plan can't take it
 *  (too many seats, or a hard cap with no overage). */
export interface PlanQuote {
  plan: string;
  usd: number | null;
  breakdown: string[];
}

/** Past every self-serve plan the vendor quotes instead. */
export const CUSTOM_PRICING: VendorEstimate = { plan: "Enterprise", monthlyUsd: null, breakdown: ["Custom pricing"] };

export const cheapestPlan = (quotes: PlanQuote[]): VendorEstimate => {
  const fitting = quotes.filter((q): q is PlanQuote & { usd: number } => q.usd !== null);
  if (fitting.length === 0) return CUSTOM_PRICING;
  const best = fitting.reduce((a, b) => (b.usd < a.usd ? b : a));
  return { plan: best.plan, monthlyUsd: best.usd, breakdown: best.breakdown };
};

/** Graduated pricing: each band's rate applies only to the units inside it. */
export const graduated = (units: number, bands: ReadonlyArray<{ upTo: number; rate: number }>): number => {
  let cost = 0;
  let from = 0;
  for (const band of bands) {
    if (units <= from) break;
    cost += (Math.min(units, band.upTo) - from) * band.rate;
    from = band.upTo;
  }
  return cost;
};

export const usd = (n: number): string =>
  `$${n.toLocaleString("en-US", { minimumFractionDigits: n < 100 ? 2 : 0, maximumFractionDigits: n < 100 ? 2 : 0 })}`;

export const count = (n: number): string => {
  if (n >= 1e9) return `${+(n / 1e9).toFixed(1)}B`;
  if (n >= 1e6) return `${+(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${+(n / 1e3).toFixed(1)}K`;
  return `${Math.round(n)}`;
};

export const gb = (n: number): string =>
  n < 10 ? `${+n.toFixed(2)} GB` : `${Math.round(n).toLocaleString("en-US")} GB`;

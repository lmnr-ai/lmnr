import { cheapestPlan, count, gb, usd, type Usage, type Vendor } from "../types";

const PRICING = { label: "pricing page", url: "https://arize.com/pricing/" };
const COOKBOOK = {
  label: "instrumentation cookbook",
  url: "https://arize.com/docs/ax/cookbooks/instrument/openinference-best-practice",
};

// Pro overage appears only in the pricing page's tooltips.
const PRO = { base: 50, spans: 50_000, gb: 10, perSpan: 0.0008, perGB: 3 };
// Arize doesn't define a span's byte size. Midpoint between plain text (4 bytes
// per token) and Braintrust's 12 with logging overhead.
const BYTES_PER_TOKEN = 8;

/** Root + agent span + one LLM span per call + one TOOL span per tool call, the
 *  same structure as Langfuse observations and PostHog events. Arize's cookbook
 *  example instruments the agent SDK and the OpenAI client together, which adds
 *  a second LLM span and a chain span per turn; that is a setup choice. */
export const arizeSpansPerTrace = (u: Usage) => 2 + u.llmCallsPerTrace + u.toolCallsPerTrace;

export const arize: Vendor = {
  id: "arize",
  name: "Arize AX",
  billingUnit: "Spans + GB ingested",
  sourceUrl: PRICING.url,
  checkedOn: "2026-12-16",
  figures: [
    { text: "Spans per run = root + agent span + 1 per LLM call + 1 per tool call", source: "assumption" },
    {
      text: "Their cookbook setup (agent SDK + OpenAI client instrumented together) logs about 3 spans per LLM call instead",
      source: COOKBOOK,
    },
    { text: "8 bytes per LLM token ingested, re-sent history included", source: "assumption" },
    { text: "Free: 25K spans, 1 GB, 15 days", source: PRICING },
    { text: "Pro: $50, 50K spans, 10 GB, 30 days, then $0.0008 per span and $3/GB", source: PRICING },
    { text: "Pro retention past 30 days is an add-on with no published price", source: PRICING },
  ],
  estimate: (usage) => {
    const spans = usage.tracesPerMonth * arizeSpansPerTrace(usage);
    const ingestedGB = (usage.tracesPerMonth * usage.tokensPerRun * BYTES_PER_TOKEN) / 1e9;
    const spanOverage = Math.max(0, spans - PRO.spans) * PRO.perSpan;
    const gbOverage = Math.max(0, ingestedGB - PRO.gb) * PRO.perGB;
    return cheapestPlan(
      [
        {
          plan: "Free",
          usd: spans <= 25_000 && ingestedGB <= 1 ? 0 : null,
          retentionDays: 15,
          breakdown: [`${count(spans)} spans / 25K included`, `${gb(ingestedGB)} / 1 GB included`],
        },
        {
          plan: "Pro",
          usd: PRO.base + spanOverage + gbOverage,
          retentionDays: 30,
          breakdown: [
            `${usd(PRO.base)} base`,
            `${count(spans)} spans / 50K included` + (spanOverage > 0 ? `, ${usd(spanOverage)} overage` : ""),
            `${gb(ingestedGB)} / 10 GB included` + (gbOverage > 0 ? `, ${usd(gbOverage)} overage` : ""),
          ],
        },
      ],
      usage.retentionDays
    );
  },
};

"use client";

import { ChevronRight } from "lucide-react";

import { STORAGE_ESTIMATE_FLAT_FROM_TOKENS } from "@/components/landing/pricing/storage-estimate";
import { formatTokens } from "@/components/landing/pricing/volume-inputs/steps";

import { type BillEstimate, type BillInputs, VENDORS } from "./model";
import { DAYS_PER_MONTH } from "./model/usage";
import { formatDate, formatKB } from "./steps";

interface Props {
  inputs: BillInputs;
  estimate: BillEstimate;
  onSource: (vendor: string) => void;
}

const Assumptions = ({ inputs, estimate: { usage, pastLaminarStorageModel }, onSource }: Props) => (
  <div className="flex flex-col gap-3 text-xs leading-relaxed text-foreground-300">
    {pastLaminarStorageModel && (
      <p className="rounded border border-yellow-400/40 bg-yellow-400/5 px-3 py-2 text-yellow-300">
        Laminar&apos;s storage estimate stops growing above {formatTokens(STORAGE_ESTIMATE_FLAT_FROM_TOKENS)} tokens per
        run, so its figure is likely low for runs this long.
      </p>
    )}
    <ul className="flex list-disc flex-col gap-1 pl-4">
      <li>
        Estimates, not quotes: one {DAYS_PER_MONTH}-day month at list prices, before tax, discounts and promotions.
      </li>
      <li>
        One trace per agent run. Each turn is one LLM call plus {inputs.toolCallsPerTurn} tool call
        {inputs.toolCallsPerTurn === 1 ? "" : "s"}, each logged as a span: {usage.spansPerTrace} spans per trace.
      </li>
      <li>
        Every turn re-sends the system prompt and the history so far, so a run totals {formatTokens(usage.tokensPerRun)}{" "}
        tokens. Platforms that log every span store that history again, at {inputs.bytesPerToken} bytes per token:{" "}
        {formatKB(usage.loggedBytesPerTrace)} per trace. Laminar stores each message once per trace and bills those
        bytes, using the same model as its pricing page calculator.
      </li>
      <li>
        The defaults describe a short agent run of about 18 KB per trace. Long agent runs can reach 0.5 MB or more per
        trace.
      </li>
      <li>Each platform is priced on its cheapest plan that seats your team and takes the usage. Retention differs.</li>
      <li>
        Signals are Laminar only and off by default. When on, they are billed per Signal run, and the estimate is
        approximate.
      </li>
    </ul>
    <details className="group">
      <summary className="flex cursor-pointer list-none items-center gap-1 hover:text-white [&::-webkit-details-marker]:hidden">
        <ChevronRight className="size-3.5 transition-transform group-open:rotate-90" />
        Sources and what each estimate counts
      </summary>
      <ul className="mt-2 flex flex-col gap-2 pl-4">
        {VENDORS.map((v) => (
          <li key={v.id}>
            <span className="text-foreground-200">{v.name}:</span> {v.pricingNote}{" "}
            <a
              href={v.sourceUrl}
              target="_blank"
              rel="noopener noreferrer"
              onClick={() => onSource(v.id)}
              className="underline hover:text-white"
            >
              Pricing page
            </a>
            , checked {formatDate(v.checkedOn)}.
          </li>
        ))}
      </ul>
    </details>
  </div>
);

export default Assumptions;

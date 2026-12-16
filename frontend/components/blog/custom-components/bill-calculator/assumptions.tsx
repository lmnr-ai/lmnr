"use client";

import { STORAGE_ESTIMATE_FLAT_FROM_TOKENS } from "@/components/landing/pricing/storage-estimate";
import { formatTokens } from "@/components/landing/pricing/volume-inputs/steps";

import AssumptionsTable from "./assumptions-table";
import { type BillEstimate, type BillInputs } from "./model";
import { DAYS_PER_MONTH } from "./model/usage";

interface Props {
  inputs: BillInputs;
  estimate: BillEstimate;
  onSource: (vendor: string) => void;
}

const Assumptions = ({ inputs, estimate: { usage, pastLaminarStorageModel }, onSource }: Props) => (
  <div className="flex flex-col gap-4 text-xs leading-relaxed text-foreground-300">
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
        Every platform must meet the same requirements: {usage.teamSize} seat{usage.teamSize === 1 ? "" : "s"} and{" "}
        {usage.retentionDays} days of full traces. Each is priced on its cheapest plan that meets both. Free tiers that
        stop accepting data at their cap only count while usage stays under it.
      </li>
      <li>
        One trace per agent run, with {usage.llmCallsPerTrace} LLM call{usage.llmCallsPerTrace === 1 ? "" : "s"} and{" "}
        {usage.toolCallsPerTrace} tool call{usage.toolCallsPerTrace === 1 ? "" : "s"}. Every call re-sends the system
        prompt and the history so far: {formatTokens(usage.tokensPerRun)} tokens per run.
      </li>
      <li>
        Each platform&apos;s units, events, spans and bytes follow its own definition, listed below with sources. Where
        a vendor publishes no figure, the table marks a neutral estimate as an assumption.
      </li>
      <li>
        The defaults describe a short agent run of about 18 KB per trace. Long agent runs can reach 0.5 MB or more per
        trace.
      </li>
      <li>
        Signals are Laminar only and {inputs.signalCoveragePct > 0 ? "on" : "off by default"}. They are billed per
        Signal run, and the estimate is approximate.
      </li>
    </ul>
    <AssumptionsTable onSource={onSource} />
  </div>
);

export default Assumptions;

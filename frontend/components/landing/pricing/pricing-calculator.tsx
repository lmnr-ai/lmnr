"use client";

import { type ReactNode, useState } from "react";

import { ElevatedSurface } from "@/components/ui/surface";
import { type Tier, TIER_ORDER } from "@/lib/billing/tiers";
import { cn } from "@/lib/utils";

import { microLabel, subSection } from "../class-names";
import { estimateLaminar, type TierEstimate, type UsageCell } from "./tier-estimate";
import VolumeInputs from "./volume-inputs";
import {
  COVERAGE_STEPS,
  DEFAULT_RUNS_IDX,
  DEFAULT_TOKENS_PER_RUN_IDX,
  RUN_STEPS,
  TOKENS_PER_RUN_STEPS,
} from "./volume-inputs/steps";

// One grid, four tier columns, so the reader compares across a row. Every cell
// is pre-formatted by `buildEstimate`; nothing here branches on a tier.
// EMPHASIS IS THE WHOLE SIGNAL: white is spent on the recommended column and
// nothing else — four equally loud ones are a table you have to read.
const GRID = "min-w-[600px] grid grid-cols-[minmax(0,1.3fr)_repeat(4,minmax(0,1fr))]";
const CELL = "px-[14px] py-3 text-left";

const emphasis = (isRecommended: boolean) => (isRecommended ? "text-white" : "text-foreground-400");
const detailEmphasis = (isRecommended: boolean) => (isRecommended ? "text-foreground-300" : "text-foreground-500");

/** Label + one cell per tier. A fragment so every cell is a direct child of the
 *  grid and the columns line up on their own. */
const Row = ({ label, children }: { label: ReactNode; children: ReactNode }) => (
  <>
    <div className="px-[14px] py-3 text-foreground-200">{label}</div>
    {children}
  </>
);

const UsageValue = ({ cell, isRecommended }: { cell: UsageCell; isRecommended: boolean }) => (
  <div className="flex flex-col items-start gap-0.5">
    <span className={emphasis(isRecommended)}>{cell.charge}</span>
    {cell.detail && <span className={cn("text-xs", detailEmphasis(isRecommended))}>{cell.detail}</span>}
  </div>
);

function TierComparison({ estimates, recommended }: { estimates: Record<Tier, TierEstimate>; recommended: Tier }) {
  return (
    <ElevatedSurface offset={3} className="rounded overflow-x-auto">
      <div className={cn(GRID, "text-sm")}>
        <div className="px-[14px] pt-4 pb-3" />
        {TIER_ORDER.map((tier) => (
          <div key={tier} className="px-[14px] pt-4 pb-3">
            <span className={cn(subSection, "text-base leading-5", emphasis(tier === recommended))}>
              {estimates[tier].name}
            </span>
          </div>
        ))}

        <div className="col-span-5 border-t mx-[14px]" />

        <Row label="Base">
          {TIER_ORDER.map((tier) => (
            <div key={tier} className={cn(CELL, emphasis(tier === recommended))}>
              {estimates[tier].base}
            </div>
          ))}
        </Row>
        <Row label="Data">
          {TIER_ORDER.map((tier) => (
            <div key={tier} className={CELL}>
              <UsageValue cell={estimates[tier].data} isRecommended={tier === recommended} />
            </div>
          ))}
        </Row>
        <Row label="Signals">
          {TIER_ORDER.map((tier) => (
            <div key={tier} className={CELL}>
              <UsageValue cell={estimates[tier].signals} isRecommended={tier === recommended} />
            </div>
          ))}
        </Row>

        <div className="col-span-5 border-t mx-[14px]" />

        <Row label={<span className="text-white">Estimated monthly total</span>}>
          {TIER_ORDER.map((tier) => (
            <div key={tier} className={cn(CELL, "pb-4", emphasis(tier === recommended))}>
              {estimates[tier].total}
              {estimates[tier].available && estimates[tier].totalUsd > 0 && (
                <span className={detailEmphasis(tier === recommended)}>/mo</span>
              )}
            </div>
          ))}
        </Row>
      </div>
    </ElevatedSurface>
  );
}

export default function PricingCalculator() {
  const [runsIdx, setRunsIdx] = useState(DEFAULT_RUNS_IDX);
  const [tokensPerRunIdx, setTokensPerRunIdx] = useState(DEFAULT_TOKENS_PER_RUN_IDX);
  const [coverageIdx, setCoverageIdx] = useState(COVERAGE_STEPS.length - 1);

  const runs = RUN_STEPS[runsIdx];
  const tokensPerRun = TOKENS_PER_RUN_STEPS[tokensPerRunIdx];
  const coveragePct = COVERAGE_STEPS[coverageIdx];
  const { tiers: estimates, recommended } = estimateLaminar(runs, tokensPerRun, coveragePct);

  return (
    <div className="w-full space-y-6">
      <p className={cn(subSection, "text-white")}>Pricing calculator</p>
      <div className="flex flex-col gap-6 w-full">
        {/* Every input the calculator has. Coverage is in there rather than
            here because where it sits relative to the two volume factors is
            part of how the multiplication reads. */}
        <VolumeInputs
          runsIdx={runsIdx}
          tokensPerRunIdx={tokensPerRunIdx}
          coverageIdx={coverageIdx}
          onRunsIdx={setRunsIdx}
          onTokensPerRunIdx={setTokensPerRunIdx}
          onCoverageIdx={setCoverageIdx}
        />
        <TierComparison estimates={estimates} recommended={recommended} />
        <p className={cn(microLabel, "text-foreground-300 text-sm")}>
          Prices above are estimates only. Storage costs are not proportional to token count due to trace compression.
          Signals are billed by tokens used during analysis by our internal Signals Agent. Signal estimates use measured
          median flow-1 costs for each trace-size bucket; actual billing costs may differ.
        </p>
      </div>
    </div>
  );
}

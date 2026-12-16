"use client";

import { useState } from "react";

import { formatTokens } from "@/components/landing/pricing/volume-inputs/steps";

import AdvancedSettings from "./advanced-settings";
import Assumptions from "./assumptions";
import MainInputs from "./main-inputs";
import { type BillInputs, DEFAULT_INPUTS, estimateBills, PRICES_VERIFIED_ON } from "./model";
import Results from "./results";
import { formatDate, formatKB } from "./steps";
import { useCalculatorTracking } from "./use-calculator-tracking";

// Server-rendered with the defaults, so the article ships a filled-in result
// that readers without JavaScript and crawlers both see.
export default function BillCalculator() {
  const [inputs, setInputs] = useState<BillInputs>(DEFAULT_INPUTS);
  const estimate = estimateBills(inputs);
  const { ref, inputChanged, advancedToggled, sourceClicked, ctaClicked } = useCalculatorTracking(inputs);
  const { usage } = estimate;

  const onChange = (input: keyof BillInputs, value: number) => {
    setInputs((prev) => ({ ...prev, [input]: value }));
    inputChanged(input);
  };

  return (
    <section
      ref={ref}
      id="bill-calculator"
      aria-labelledby="bill-calculator-title"
      className="not-typeset my-8 flex scroll-mt-28 flex-col gap-6 rounded-lg border border-white/10 bg-white/[0.02] p-4 sm:p-6"
    >
      <div className="flex flex-col gap-1">
        {/* Not a heading: the article's own section heading introduces it. */}
        <p id="bill-calculator-title" className="text-lg font-medium text-white">
          Monthly bill calculator
        </p>
        <p className="text-xs text-foreground-400">
          Estimates only · Prices verified on {formatDate(PRICES_VERIFIED_ON)}
        </p>
      </div>
      <MainInputs inputs={inputs} onChange={onChange} />
      <p className="text-xs text-foreground-300">
        {usage.tracesPerMonth.toLocaleString("en-US")} traces a month · {formatTokens(usage.tokensPerRun)} tokens and{" "}
        {formatKB(usage.loggedBytesPerTrace)} logged per trace · {usage.spansPerTrace} spans per trace
      </p>
      <AdvancedSettings inputs={inputs} onChange={onChange} onToggle={advancedToggled} />
      <Results results={estimate.results} onCta={ctaClicked} />
      <Assumptions inputs={inputs} estimate={estimate} onSource={sourceClicked} />
    </section>
  );
}

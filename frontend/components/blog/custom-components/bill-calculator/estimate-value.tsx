"use client";

import { type VendorResult } from "./model";
import { usd } from "./model/types";

const DEMO_URL = "https://cal.com/robert-lmnr/demo";

interface Props {
  result: VendorResult;
  onCta: (vendor: string, plan: string) => void;
}

/** "$42.60/mo", or "Custom pricing" past self-serve: plain text for every
 *  vendor, plus Laminar's own Book demo link. */
const EstimateValue = ({ result, onCta }: Props) => {
  if (result.monthlyUsd !== null) {
    return (
      <span className="whitespace-nowrap tabular-nums text-white">
        {usd(result.monthlyUsd)}
        <span className="text-foreground-400">/mo</span>
      </span>
    );
  }
  return (
    <span className="flex flex-col items-start gap-1">
      <span className="text-white">Custom pricing</span>
      {result.cta === "book_demo" && (
        <a
          href={DEMO_URL}
          target="_blank"
          rel="noopener noreferrer"
          onClick={() => onCta(result.vendor.id, result.plan)}
          className="rounded bg-primary px-2.5 py-1 text-xs font-medium text-primary-foreground hover:bg-primary/90"
        >
          Book demo
        </a>
      )}
    </span>
  );
};

export default EstimateValue;

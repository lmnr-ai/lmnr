"use client";

import { cn } from "@/lib/utils";

import EstimateValue from "./estimate-value";
import { type VendorResult } from "./model";

interface Props {
  results: VendorResult[];
  onCta: (vendor: string, plan: string) => void;
}

const LowestBadge = () => (
  <span className="rounded bg-primary/15 px-1.5 py-0.5 text-[11px] font-medium text-primary-text">Lowest estimate</span>
);

// Cards below `md`, a table above: six vendors with breakdowns don't fit a
// phone-width table without scrolling sideways. Both are in the HTML so the
// server-rendered result is complete either way.
const Results = ({ results, onCta }: Props) => (
  <>
    <ul className="flex flex-col gap-3 md:hidden">
      {results.map((r) => (
        <li
          key={r.vendor.id}
          className={cn("rounded-md border p-3", r.isLowest ? "border-primary/50" : "border-white/10")}
        >
          <div className="flex items-start justify-between gap-3">
            <div className="flex min-w-0 flex-col gap-0.5">
              <span className="flex flex-wrap items-center gap-2 font-medium text-white">
                {r.vendor.name}
                {r.isLowest && <LowestBadge />}
              </span>
              <span className="text-xs text-foreground-400">
                {r.plan} · {r.vendor.billingUnit}
              </span>
            </div>
            <EstimateValue result={r} onCta={onCta} />
          </div>
          <p className="mt-2 text-xs text-foreground-300">{r.breakdown.join(" · ")}</p>
        </li>
      ))}
    </ul>

    {/* Cell padding, borders and colors come from the article's own table styles. */}
    <div className="typeset-scroll hidden md:block">
      <table>
        <thead>
          <tr>
            <th>Platform</th>
            <th>Plan</th>
            <th>Estimate</th>
            <th>How it adds up</th>
          </tr>
        </thead>
        <tbody>
          {results.map((r) => (
            <tr key={r.vendor.id}>
              <td>
                <span className="flex flex-col items-start gap-1">
                  <span className="font-medium text-white">{r.vendor.name}</span>
                  <span className="text-xs text-foreground-400">{r.vendor.billingUnit}</span>
                  {r.isLowest && <LowestBadge />}
                </span>
              </td>
              <td className="whitespace-nowrap">{r.plan}</td>
              <td>
                <EstimateValue result={r} onCta={onCta} />
              </td>
              <td className="text-xs">
                {r.breakdown.map((line) => (
                  <span key={line} className="block">
                    {line}
                  </span>
                ))}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  </>
);

export default Results;

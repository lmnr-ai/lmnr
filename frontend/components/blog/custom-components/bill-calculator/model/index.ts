import { STORAGE_ESTIMATE_FLAT_FROM_TOKENS } from "@/components/landing/pricing/storage-estimate";

import { type Vendor, type VendorEstimate } from "./types";

export type { Figure } from "./types";
import { type BillInputs, deriveUsage, type Usage } from "./usage";
import { arize } from "./vendors/arize";
import { braintrust } from "./vendors/braintrust";
import { laminar } from "./vendors/laminar";
import { langfuse } from "./vendors/langfuse";
import { langsmith } from "./vendors/langsmith";
import { posthog } from "./vendors/posthog";

export const VENDORS: Vendor[] = [laminar, langfuse, langsmith, braintrust, posthog, arize];

/** The oldest check, so "verified on" never overstates how fresh a price is. */
export const PRICES_VERIFIED_ON = VENDORS.map((v) => v.checkedOn).sort()[0];

export interface VendorResult extends VendorEstimate {
  vendor: Vendor;
  isLowest: boolean;
}

export interface BillEstimate {
  usage: Usage;
  results: VendorResult[];
  /** Laminar's storage estimate stops growing here, so it reads low for longer runs. */
  pastLaminarStorageModel: boolean;
}

// Cheapest first; a quote ranks by its list price if it has one, else last. Ties sort by name, so list order gives Laminar no edge.
export const estimateBills = (inputs: BillInputs): BillEstimate => {
  const usage = deriveUsage(inputs);
  const estimates = VENDORS.map((vendor) => ({ vendor, ...vendor.estimate(usage, inputs) }));
  const sortKey = (e: VendorEstimate) => e.monthlyUsd ?? e.listUsd ?? Infinity;
  const lowest = Math.min(...estimates.map(sortKey));
  const results = estimates
    .map((e) => ({ ...e, isLowest: sortKey(e) === lowest && lowest !== Infinity }))
    .sort((a, b) => sortKey(a) - sortKey(b) || a.vendor.name.localeCompare(b.vendor.name));
  return { usage, results, pastLaminarStorageModel: usage.tokensPerRun > STORAGE_ESTIMATE_FLAT_FROM_TOKENS };
};

export { type BillInputs, DEFAULT_INPUTS } from "./usage";

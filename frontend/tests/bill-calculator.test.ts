import assert from "node:assert/strict";
import test from "node:test";

import { DEFAULT_INPUTS, estimateBills } from "../components/blog/custom-components/bill-calculator/model";
import {
  type BillInputs,
  deriveUsage,
  tokensPerRun,
  type Usage,
} from "../components/blog/custom-components/bill-calculator/model/usage";
import { braintrust } from "../components/blog/custom-components/bill-calculator/model/vendors/braintrust";
import { langfuse } from "../components/blog/custom-components/bill-calculator/model/vendors/langfuse";
import { langsmith } from "../components/blog/custom-components/bill-calculator/model/vendors/langsmith";
import { posthog } from "../components/blog/custom-components/bill-calculator/model/vendors/posthog";
import { estimatedStoredBytesPerRun } from "../components/landing/pricing/storage-estimate";
import { estimateLaminar } from "../components/landing/pricing/tier-estimate";
import { TIER_RETENTION } from "../lib/billing/retention";

const usage = (over: Partial<Usage>): Usage => ({
  tracesPerMonth: 0,
  tokensPerRun: 0,
  llmCallsPerTrace: 0,
  toolCallsPerTrace: 0,
  scoresPerTrace: 0,
  teamSize: 5,
  retentionDays: 30,
  ...over,
});

const monthly = (inputs: Partial<BillInputs>, vendor: string) =>
  estimateBills({ ...DEFAULT_INPUTS, ...inputs }).results.find((r) => r.vendor.id === vendor)!;

test("default inputs match the 'about 18 KB per trace' the assumptions state", () => {
  const bytes = estimatedStoredBytesPerRun(tokensPerRun(DEFAULT_INPUTS));
  assert.ok(bytes >= 17_500 && bytes < 18_500, `got ${bytes}`);
});

test("Laminar's article estimate is the pricing page's total for the cheapest plan meeting seats and retention", () => {
  for (const tracesPerDay of [10, 1_000, 25_000, 1_000_000]) {
    for (const turnsPerRun of [1, 4, 30]) {
      for (const teamSize of [1, 5]) {
        for (const retentionDays of [7, 30, 365]) {
          for (const signalCoveragePct of [0, 50]) {
            const inputs = { ...DEFAULT_INPUTS, tracesPerDay, turnsPerRun, teamSize, retentionDays, signalCoveragePct };
            const u = deriveUsage(inputs);
            const page = estimateLaminar(u.tracesPerMonth, u.tokensPerRun, signalCoveragePct);
            const laminar = estimateBills(inputs).results.find((r) => r.vendor.id === "laminar")!;
            if (page.recommended === "enterprise") {
              assert.equal(laminar.monthlyUsd, null);
              assert.equal(laminar.cta, "book_demo");
              continue;
            }
            const candidates = (["free", "hobby", "pro"] as const).filter(
              (t) =>
                page.tiers[t].available &&
                (t !== "free" || teamSize === 1) &&
                (TIER_RETENTION[t].windowDays ?? 0) >= retentionDays
            );
            const cheapest = Math.min(...candidates.map((t) => page.tiers[t].totalUsd));
            assert.equal(laminar.monthlyUsd, cheapest);
            assert.equal(laminar.cta, undefined);
          }
        }
      }
    }
  }
});

test("only Laminar gets a call to action", () => {
  const { results } = estimateBills({ ...DEFAULT_INPUTS, tracesPerDay: 1_000_000, turnsPerRun: 100 });
  for (const r of results) if (r.vendor.id !== "laminar") assert.equal(r.cta, undefined);
});

test("results sort cheapest first, ties by name", () => {
  const { results } = estimateBills({ ...DEFAULT_INPUTS, tracesPerDay: 10, teamSize: 1, retentionDays: 14 });
  const free = results.filter((r) => r.monthlyUsd === 0).map((r) => r.vendor.name);
  assert.deepEqual(
    free,
    [...free].sort((a, b) => a.localeCompare(b))
  );
  const keys = results.map((r) => r.monthlyUsd ?? r.listUsd ?? Infinity);
  assert.deepEqual(
    keys,
    [...keys].sort((a, b) => a - b)
  );
});

test("plans that keep data for less than the required retention don't count", () => {
  // Braintrust Starter keeps 14 days, Laminar Free 7.
  const small = { tracesPerDay: 10, teamSize: 1 };
  assert.equal(monthly({ ...small, retentionDays: 14 }, "braintrust").plan, "Starter");
  assert.equal(monthly({ ...small, retentionDays: 30 }, "braintrust").plan, "Pro");
  assert.equal(monthly({ ...small, retentionDays: 30 }, "laminar").plan, "Pro");
  // PostHog keeps full inputs and outputs 30 days on every plan; Arize's extension has no price.
  assert.equal(monthly({ retentionDays: 90 }, "posthog").monthlyUsd, null);
  assert.equal(monthly({ retentionDays: 90 }, "arize").monthlyUsd, null);
  // LangSmith past 14 days bills the extended upgrade on every trace.
  assert.equal(monthly({ tracesPerDay: 1_000, retentionDays: 14 }, "langsmith").monthlyUsd, 295);
  assert.equal(monthly({ tracesPerDay: 1_000, retentionDays: 30 }, "langsmith").monthlyUsd, 370);
});

// Outputs of each vendor's own pricing page calculator for the same inputs (2026-12-16).
test("LangSmith matches its calculator (5 seats; 2 seats at 100K)", () => {
  const bill = (tracesPerMonth: number, teamSize: number) =>
    langsmith.estimate(usage({ tracesPerMonth, teamSize, retentionDays: 14 }), DEFAULT_INPUTS).monthlyUsd;
  assert.equal(bill(30_000, 5), 295);
  assert.equal(bill(300_000, 5), 1_645);
  assert.equal(bill(1_000_000, 5), 5_145);
  assert.equal(bill(100_000, 2), 528);
});

test("Langfuse matches its calculator on Core", () => {
  // No calls per trace = 2 units per trace (trace + root observation).
  const bill = (units: number) => langfuse.estimate(usage({ tracesPerMonth: units / 2 }), DEFAULT_INPUTS).monthlyUsd!;
  assert.equal(bill(270_000).toFixed(2), "42.60");
  assert.equal(bill(2_700_000), 220);
  assert.equal(bill(27_000_000), 1_836);
});

test("PostHog matches its calculator", () => {
  // No calls per trace = 2 events per trace ($ai_trace + agent span).
  const bill = (events: number) => posthog.estimate(usage({ tracesPerMonth: events / 2 }), DEFAULT_INPUTS).monthlyUsd!;
  assert.equal(bill(240_000), 33.25);
  assert.equal(Math.round(bill(2_400_000)), 198);
  assert.equal(Math.round(bill(24_000_000)), 1_640);
});

test("Braintrust matches its calculator's storage formula (Pro, 30 days)", () => {
  const bill = (tracesPerMonth: number) =>
    braintrust.estimate(usage({ tracesPerMonth, tokensPerRun: 6_500 }), DEFAULT_INPUTS).monthlyUsd!;
  assert.equal(bill(30_000), 249);
  assert.equal(bill(300_000).toFixed(2), "299.38");
  assert.equal(bill(3_000_000).toFixed(2), "887.79");
});

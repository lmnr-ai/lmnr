import assert from "node:assert/strict";
import test from "node:test";

import { DEFAULT_INPUTS, estimateBills } from "../components/blog/custom-components/bill-calculator/model";
import {
  deriveUsage,
  tokensPerRun,
  type Usage,
} from "../components/blog/custom-components/bill-calculator/model/usage";
import { langfuse } from "../components/blog/custom-components/bill-calculator/model/vendors/langfuse";
import { langsmith } from "../components/blog/custom-components/bill-calculator/model/vendors/langsmith";
import { posthog } from "../components/blog/custom-components/bill-calculator/model/vendors/posthog";
import { estimatedStoredBytesPerRun } from "../components/landing/pricing/storage-estimate";
import { estimateLaminar } from "../components/landing/pricing/tier-estimate";

const usage = (over: Partial<Usage>): Usage => ({
  tracesPerMonth: 0,
  tokensPerRun: 0,
  spansPerTrace: 0,
  spansPerMonth: 0,
  loggedBytesPerTrace: 0,
  loggedGBPerMonth: 0,
  scoresPerMonth: 0,
  teamSize: 1,
  ...over,
});

test("default inputs describe a ~17–18 KB billed trace", () => {
  const bytes = estimatedStoredBytesPerRun(tokensPerRun(DEFAULT_INPUTS));
  assert.ok(bytes >= 17_000 && bytes <= 18_500, `got ${bytes}`);
});

test("Laminar's article estimate is the pricing page's total for the cheapest seating plan", () => {
  for (const tracesPerDay of [10, 1_000, 25_000, 1_000_000]) {
    for (const turnsPerRun of [1, 4, 30]) {
      for (const teamSize of [1, 5]) {
        for (const signalCoveragePct of [0, 50]) {
          const inputs = { ...DEFAULT_INPUTS, tracesPerDay, turnsPerRun, teamSize, signalCoveragePct };
          const u = deriveUsage(inputs);
          const page = estimateLaminar(u.tracesPerMonth, u.tokensPerRun, signalCoveragePct);
          const laminar = estimateBills(inputs).results.find((r) => r.vendor.id === "laminar")!;
          if (page.recommended === "enterprise") {
            assert.equal(laminar.monthlyUsd, null);
            assert.equal(laminar.cta, "book_demo");
            continue;
          }
          const candidates = (["free", "hobby", "pro"] as const).filter(
            (t) => page.tiers[t].available && (t !== "free" || teamSize === 1)
          );
          const cheapest = Math.min(...candidates.map((t) => page.tiers[t].totalUsd));
          assert.equal(laminar.monthlyUsd, cheapest);
          assert.equal(laminar.cta, undefined);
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
  const { results } = estimateBills({ ...DEFAULT_INPUTS, tracesPerDay: 10, teamSize: 1 });
  const names = results.map((r) => r.vendor.name);
  assert.deepEqual(
    names,
    [...names].sort((a, b) => a.localeCompare(b))
  );
  assert.ok(results.every((r) => r.monthlyUsd === 0 && r.isLowest));
});

// Example bills published on each vendor's own pricing page.
test("Langfuse matches its published examples", () => {
  assert.equal(langfuse.estimate(usage({ tracesPerMonth: 200_000, teamSize: 5 }), DEFAULT_INPUTS).monthlyUsd, 37);
  assert.equal(langfuse.estimate(usage({ tracesPerMonth: 1_000_000, teamSize: 5 }), DEFAULT_INPUTS).monthlyUsd, 101);
  // Published as $551 on Pro ($199); Core is the same overage on a $29 base.
  assert.equal(langfuse.estimate(usage({ tracesPerMonth: 5_000_000, teamSize: 5 }), DEFAULT_INPUTS).monthlyUsd, 381);
});

test("PostHog matches its published examples", () => {
  const bill = (events: number) => posthog.estimate(usage({ spansPerMonth: events }), DEFAULT_INPUTS).monthlyUsd!;
  assert.equal(Math.round(bill(1_000_000)), 100);
  assert.equal(Math.round(bill(10_000_000)), 730);
});

test("LangSmith matches its calculator: 2 seats, 100K traces", () => {
  assert.equal(langsmith.estimate(usage({ tracesPerMonth: 100_000, teamSize: 2 }), DEFAULT_INPUTS).monthlyUsd, 528);
});

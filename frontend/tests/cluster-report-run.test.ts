import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { NEW_CLUSTER_DELAY_MS, type ReportRun, reportAfterDelay } from "@/lib/actions/signal-clusters/report-run";

const REPORT = "## Overview\nThe agent loops on a failing tool call.";

/** Records every step so a test can assert the agent ran only after the delay. */
const harness = (delayMs: number, answer: { answer: string; error?: string } = { answer: REPORT }) => {
  const steps: string[] = [];
  const run: ReportRun = {
    runAgent: async (timeoutMs) => {
      steps.push(`agent:${timeoutMs}`);
      return answer;
    },
    budgetMs: 25 * 60_000,
    delayMs,
    sleep: async (ms) => void steps.push(`sleep:${ms}`),
  };
  return { run, steps };
};

describe("reportAfterDelay", () => {
  it("sleeps before a new cluster's agent starts, and gives the agent the rest of the budget", async () => {
    const { run, steps } = harness(NEW_CLUSTER_DELAY_MS);
    assert.deepEqual(await reportAfterDelay(run), { report: REPORT });
    assert.deepEqual(steps, [`sleep:${2 * 60_000}`, `agent:${23 * 60_000}`]);
  });

  it("starts at once without a delay", async () => {
    const { run, steps } = harness(0);
    assert.deepEqual(await reportAfterDelay(run), { report: REPORT });
    assert.deepEqual(steps, [`agent:${25 * 60_000}`]);
  });

  it("fails on an empty answer or an agent error", async () => {
    assert.ok("error" in (await reportAfterDelay(harness(0, { answer: "  " }).run)));
    assert.deepEqual(await reportAfterDelay(harness(0, { answer: "", error: "aborted" }).run), { error: "aborted" });
  });
});

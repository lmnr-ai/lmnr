import assert from "node:assert/strict";
import test from "node:test";

import { estimateDataGB, estimatedStoredBytesPerRun } from "../components/landing/pricing/storage-estimate";
import { TOKENS_PER_RUN_STEPS } from "../components/landing/pricing/volume-inputs/steps";

test("uses the sampled storage estimate at each pricing page slider step", () => {
  const sampled = [2_763, 6_883, 13_682, 27_032, 65_153, 122_634, 217_479, 383_035, 447_826, 447_826];
  assert.deepEqual(TOKENS_PER_RUN_STEPS.map(estimatedStoredBytesPerRun), sampled);
});

test("interpolates between samples, scales below the first and clamps at the top", () => {
  assert.equal(estimatedStoredBytesPerRun(7_500), (13_682 + 27_032) / 2);
  assert.equal(estimatedStoredBytesPerRun(500), 2_763 / 2);
  assert.equal(estimatedStoredBytesPerRun(0), 0);
  assert.equal(estimatedStoredBytesPerRun(5_000_000), 447_826);
});

test("keeps the 1M storage estimate from falling below 500K", () => {
  assert.equal(estimatedStoredBytesPerRun(500_000), 447_826);
  assert.equal(estimatedStoredBytesPerRun(1_000_000), 447_826);
});

test("converts per-run storage to monthly gigabytes", () => {
  assert.equal(estimateDataGB(1_000, 100_000), 0.217479);
});

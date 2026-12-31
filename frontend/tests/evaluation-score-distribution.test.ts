import assert from "node:assert/strict";
import { it } from "node:test";

import { calculateScoreDistribution } from "@/lib/actions/evaluation/utils";

it("counts large evaluations without spreading scores into function arguments", () => {
  const rows = Array.from({ length: 200_000 }, (_, i) => ({ scores: { acc: i % 2 } }));
  const buckets = calculateScoreDistribution(rows, "acc");
  assert.deepEqual(
    buckets.map((b) => b.heights[0]),
    [100_000, 0, 0, 0, 0, 0, 0, 0, 0, 100_000]
  );
});

it("keeps interior boundaries exclusive and includes the maximum", () => {
  const rows = [-5, -4, 0, 5, NaN, null].map((acc) => ({ scores: { acc } }));
  assert.deepEqual(
    calculateScoreDistribution(rows, "acc").map((b) => b.heights[0]),
    [1, 1, 0, 0, 0, 1, 0, 0, 0, 1]
  );
});

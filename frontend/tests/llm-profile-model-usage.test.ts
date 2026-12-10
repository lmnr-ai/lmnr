import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { describeModelUsage } from "@/components/workspace/llm-profiles/models-list/usage";

describe("describeModelUsage", () => {
  it("is null when nothing pins the model", () => {
    assert.equal(describeModelUsage(undefined), null);
    assert.equal(describeModelUsage({ signals: 0, featureRoutes: 0 }), null);
  });

  it("counts signals and feature routes with plurals", () => {
    assert.equal(describeModelUsage({ signals: 1, featureRoutes: 0 }), "Used by 1 signal");
    assert.equal(describeModelUsage({ signals: 2, featureRoutes: 0 }), "Used by 2 signals");
    assert.equal(describeModelUsage({ signals: 0, featureRoutes: 1 }), "Used by 1 LLM feature route");
    assert.equal(describeModelUsage({ signals: 3, featureRoutes: 2 }), "Used by 3 signals and 2 LLM feature routes");
  });
});

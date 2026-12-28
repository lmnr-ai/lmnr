import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { CustomModelCostsSchema, UpsertCustomModelCostSchema } from "@/lib/actions/custom-model-costs/schema";

const PROJECT_ID = "00000000-0000-4000-8000-000000000001";

describe("CustomModelCostsSchema", () => {
  it("accepts standard LiteLLM cost keys including cache, audio, reasoning, batch, threshold, and tier variants", () => {
    const valid = CustomModelCostsSchema.safeParse({
      input_cost_per_token: 0.000003,
      output_cost_per_token: 0.000009,
      cache_read_input_token_cost: 0.0000003,
      cache_creation_input_token_cost: 0.00000375,
      cache_creation_input_token_cost_above_1hr: 0.000006,
      input_cost_per_audio_token: 0.00001,
      output_cost_per_audio_token: 0.00002,
      output_cost_per_reasoning_token: 0.000015,
      input_cost_per_token_batches: 0.0000015,
      output_cost_per_token_batches: 0.0000045,
      input_cost_per_token_above_200k_tokens: 0.000006,
      input_cost_per_token_flex: 0.0000015,
      output_cost_per_token_priority: 0.000018,
    });
    assert.ok(valid.success);
  });

  it("accepts a single input or output cost key to match the settings UI", () => {
    assert.ok(CustomModelCostsSchema.safeParse({ input_cost_per_token: 0.000003 }).success);
    assert.ok(CustomModelCostsSchema.safeParse({ output_cost_per_token: 0.000009 }).success);
  });

  it("rejects unknown keys and names the expected LiteLLM keys", () => {
    const result = UpsertCustomModelCostSchema.safeParse({
      projectId: PROJECT_ID,
      provider: "openai",
      model: "fresh-wrong",
      costs: { input: 0.000003, output: 0.000009 },
    });
    assert.ok(!result.success);
    const message = result.error.issues.map((issue) => issue.message).join(" ");
    assert.match(message, /input/);
    assert.match(message, /input_cost_per_token/);
    assert.match(message, /output_cost_per_token/);
  });

  it("rejects empty costs or entries missing both input_cost_per_token and output_cost_per_token", () => {
    assert.ok(!CustomModelCostsSchema.safeParse({}).success);
    assert.ok(!CustomModelCostsSchema.safeParse({ cache_read_input_token_cost: 0.000001 }).success);
  });

  it("rejects negative cost values", () => {
    assert.ok(
      !CustomModelCostsSchema.safeParse({ input_cost_per_token: -0.001, output_cost_per_token: 0.001 }).success
    );
  });
});

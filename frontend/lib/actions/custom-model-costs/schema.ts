import { z } from "zod/v4";

// Must match the keys read by `app-server/src/language_model/costs/cost_calculator.rs`.
const BASE_COST_KEYS = new Set([
  "input_cost_per_token",
  "output_cost_per_token",
  "cache_creation_input_token_cost",
  "cache_read_input_token_cost",
  "cache_creation_input_token_cost_above_1hr",
  "input_cost_per_audio_token",
  "output_cost_per_audio_token",
  "output_cost_per_reasoning_token",
  "input_cost_per_token_batches",
  "output_cost_per_token_batches",
  "input_cost_per_audio_token_batches",
  "output_cost_per_audio_token_batches",
  "output_cost_per_reasoning_token_batches",
]);

const THRESHOLD_COST_KEY_RE =
  /^(?:input_cost_per_token|output_cost_per_token|cache_creation_input_token_cost|cache_read_input_token_cost|cache_creation_input_token_cost_above_1hr)_above_\d+k?_tokens$/;

const TIER_SUFFIX_RE = /_(?:flex|priority)$/;

function isValidCostKey(key: string): boolean {
  const baseKey = key.replace(TIER_SUFFIX_RE, "");
  return BASE_COST_KEYS.has(baseKey) || THRESHOLD_COST_KEY_RE.test(baseKey);
}

export const CustomModelCostsSchema = z
  .record(z.string(), z.number().nonnegative("Cost values must not be negative"))
  .superRefine((costs, ctx) => {
    const unknownKeys = Object.keys(costs).filter((key) => !isValidCostKey(key));
    if (unknownKeys.length > 0) {
      ctx.addIssue({
        code: "custom",
        message: `Unsupported cost key(s): ${unknownKeys.join(", ")}. Expected LiteLLM keys such as input_cost_per_token and output_cost_per_token (or cache/audio/reasoning/batch/threshold variants).`,
      });
    }

    if (!("input_cost_per_token" in costs) && !("output_cost_per_token" in costs)) {
      ctx.addIssue({
        code: "custom",
        message: "At least one of input_cost_per_token or output_cost_per_token is required.",
      });
    }
  });

export const UpsertCustomModelCostSchema = z.object({
  id: z.guid().optional(),
  projectId: z.guid(),
  provider: z.string().optional(),
  model: z.string().min(1, "Model name is required"),
  costs: CustomModelCostsSchema,
  previousModel: z.string().optional(),
  previousProvider: z.string().optional(),
});

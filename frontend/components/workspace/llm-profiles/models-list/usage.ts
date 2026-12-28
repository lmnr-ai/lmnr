import { type LlmModelUsage } from "@/lib/actions/llm-profiles/schema";

const plural = (n: number, noun: string) => `${n} ${noun}${n === 1 ? "" : "s"}`;

/** "Used by 2 signals and 1 LLM feature route", or null when nothing pins the model. */
export const describeModelUsage = (usage?: LlmModelUsage): string | null => {
  if (!usage) return null;
  const parts = [
    usage.signals > 0 ? plural(usage.signals, "signal") : null,
    usage.featureRoutes > 0 ? plural(usage.featureRoutes, "LLM feature route") : null,
  ].filter((part) => part !== null);
  return parts.length > 0 ? `Used by ${parts.join(" and ")}` : null;
};

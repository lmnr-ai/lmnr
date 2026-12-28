import { z } from "zod/v4";

import { assertProjectHasSignals } from "@/lib/actions/usage/plan-gates";
import { callAppServer } from "@/lib/api/backend";
import { fieldsByName, SignalFieldsSchema } from "@/lib/signals/fields";

const ExecuteSignalSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  signal: z.object({
    prompt: z.string().min(1, { error: "Prompt is required" }),
    fields: SignalFieldsSchema,
  }),
  // StepConfig route fields; both or neither. Absent = the server's env LLM.
  llmProfileId: z.guid().optional(),
  model: z.string().trim().min(1).optional(),
});

// app-server's `TestSignalRunResult`: the outcome is tagged by `result`.
const SignalTestResponseSchema = z.object({
  result: z.enum(["event", "noEvent", "skipped", "failed"]),
  finding: z.object({ attributes: z.record(z.string(), z.unknown()) }).optional(),
  error: z.string().optional(),
});

export const executeSignal = async (input: z.infer<typeof ExecuteSignalSchema>) => {
  const { projectId, traceId, signal, llmProfileId, model } = ExecuteSignalSchema.parse(input);
  await assertProjectHasSignals(projectId);

  const response = await callAppServer(`/projects/${projectId}/signal-test`, {
    method: "POST",
    body: { traceId, signalPrompt: signal.prompt, fields: fieldsByName(signal.fields), llmProfileId, model },
  });

  const outcome = SignalTestResponseSchema.parse(response);

  if (outcome.result === "failed") {
    throw new Error(outcome.error ?? "Signal run failed");
  }

  return outcome.finding?.attributes ?? "Event was not identified in trace.";
};

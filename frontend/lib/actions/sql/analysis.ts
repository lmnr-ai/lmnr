import { z } from "zod/v4";

import { callAppServer } from "@/lib/api/backend";

import { resolveSqlActor } from "./actor";

const AnalysisQuerySchema = z.object({
  projectId: z.guid(),
  query: z.string().min(1, { error: "Query is required." }),
  parameters: z.looseObject({}).optional(),
  signalAnalysis: z.enum(["plan", "run"]),
});

/**
 * A SQL editor query, which may call `signal()`. app-server answers with the rows as JSON,
 * a 409 `analysis_required` with the counts (`plan`), or, once the analysis is accepted
 * (`run`), an NDJSON stream of progress and then the rows. The response passes through
 * unread, so the stream reaches the browser as it is written.
 */
export const runAnalysisQuery = async (input: z.infer<typeof AnalysisQuerySchema>): Promise<Response> => {
  const { projectId, query, parameters, signalAnalysis } = AnalysisQuerySchema.parse(input);
  const actor = await resolveSqlActor();

  const res = await fetch(`${process.env.BACKEND_URL}/api/v1/projects/${projectId}/sql/query`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ query, parameters, actor, signalAnalysis }),
    cache: "no-store",
  });
  if (res.status >= 500) {
    throw new Error((await res.text().catch(() => "")) || `App server responded with ${res.status}`);
  }
  return new Response(res.body, {
    status: res.status,
    headers: { "Content-Type": res.headers.get("content-type") ?? "application/json" },
  });
};

const CancelAnalysisSchema = z.object({
  projectId: z.guid(),
  analysisId: z.guid(),
});

export const cancelAnalysis = async (input: z.infer<typeof CancelAnalysisSchema>) => {
  const { projectId, analysisId } = CancelAnalysisSchema.parse(input);
  return callAppServer(`/projects/${projectId}/sql/analyses/${analysisId}/cancel`, { method: "POST" });
};

const RunningAnalysisSchema = z.object({
  projectId: z.guid(),
  query: z.string().min(1, { error: "Query is required." }),
  parameters: z.looseObject({}).optional(),
});

/**
 * The analysis still running for this query, its parameters and the signed-in reader, the
 * one running it with `plan` or `run` would attach to: how the editor finds an analysis it
 * stopped following when the page was left or reloaded. `null` when there is none.
 */
export const findRunningAnalysis = async (
  input: z.infer<typeof RunningAnalysisSchema>
): Promise<{ analysis: { id: string } | null }> => {
  const { projectId, query, parameters } = RunningAnalysisSchema.parse(input);
  const actor = await resolveSqlActor();
  return callAppServer(`/projects/${projectId}/sql/analyses/running`, {
    method: "POST",
    body: { query, parameters: parameters ?? {}, actor },
  });
};

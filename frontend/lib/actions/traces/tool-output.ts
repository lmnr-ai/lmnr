import { z } from "zod/v4";

import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import { findCallResult, toolOutputText } from "@/lib/traces/tool-output";
import { tryParse } from "@/lib/traces/trajectory";

export const GetToolOutputSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The call's TOOL span. */
  spanId: z.guid().optional(),
  /**
   * The call's id, for a call with no TOOL span, or one that recorded no output. Can be long: LiteLLM puts Gemini's
   * thought signature in it.
   */
  callId: z.string().min(1).max(8192).optional(),
});

const SPAN_OUTPUT_QUERY = `
  SELECT output
  FROM spans
  WHERE trace_id = {traceId: UUID} AND span_id = {spanId: UUID}
  LIMIT 1
`;

const CALL_RESULT_QUERY = `
  SELECT message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND NOT is_output AND role IN ('tool', 'user', 'other')
    AND countSubstrings(message, {callId: String}) > 0
  ORDER BY message_index
  LIMIT 5
`;

/** A tool call's whole output as text, from its TOOL span, else as the next LLM call received it; null without one. */
export const getToolOutput = async (
  input: z.infer<typeof GetToolOutputSchema>,
  options: { actor?: SqlActor } = {}
): Promise<{ output: string | null }> => {
  const { projectId, traceId, spanId, callId } = GetToolOutputSchema.parse(input);
  if (spanId) {
    const [span] = await executeQuery<{ output: string }>(
      { query: SPAN_OUTPUT_QUERY, parameters: { traceId, spanId }, projectId },
      { actor: options.actor }
    );
    const output = span?.output ? toolOutputText(tryParse(span.output)) : null;
    if (output) return { output };
  }
  if (!callId) return { output: null };
  const rows = await executeQuery<{ message: string }>(
    { query: CALL_RESULT_QUERY, parameters: { traceId, callId }, projectId },
    { actor: options.actor }
  );
  return {
    output: findCallResult(
      rows.map((row) => row.message),
      callId
    ),
  };
};

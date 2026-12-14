import { z } from "zod/v4";

import { type ResolveOptions, resolvePreviews } from "@/lib/actions/spans/previews/resolve";
import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import {
  assembleTranscriptTrajectory,
  linkToolCalls,
  parseTrajectorySteps,
  planTrajectoryPreviews,
  type TranscriptTrajectory,
} from "@/lib/traces/trajectory";

const SpanSchema = z.object({ spanId: z.string(), name: z.string(), startTime: z.number() });

export const GetTranscriptTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The trace's finished LLM / CACHED spans, for their start times and names. */
  llmSpans: z.array(SpanSchema),
  /** The trace's TOOL spans, to link tool calls to. */
  toolSpans: z.array(SpanSchema.extend({ callId: z.string().optional() })),
});

// Outputs only: the role filter becomes the view's `roles` argument, so inputs, system prompts and tool results are
// not looked up. Every output is `assistant` in the view.
const OUTPUTS_QUERY = `
  SELECT span_id, position, message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND is_output AND role = 'assistant'
  ORDER BY message_index
`;

/**
 * The transcript's row previews from the trajectory: each LLM call's output and each tool call's arguments, rendered
 * by the same pipeline as span previews. Spans it does not cover keep the span previews.
 */
export const getTranscriptTrajectory = async (
  input: z.infer<typeof GetTranscriptTrajectorySchema>,
  options: ResolveOptions & { actor?: SqlActor } = {}
): Promise<TranscriptTrajectory> => {
  const { projectId, traceId, llmSpans, toolSpans } = GetTranscriptTrajectorySchema.parse(input);
  const rows = await executeQuery<{ span_id: string; position: number; message: string }>(
    { query: OUTPUTS_QUERY, parameters: { traceId }, projectId },
    { actor: options.actor }
  );

  const steps = linkToolCalls(
    parseTrajectorySteps(rows.map((r) => ({ spanId: r.span_id, position: Number(r.position), message: r.message }))),
    llmSpans,
    toolSpans
  );
  const { rawSpans, spanTypes } = planTrajectoryPreviews(steps, llmSpans, toolSpans);
  const rendered =
    rawSpans.length > 0
      ? await resolvePreviews(
          rawSpans,
          rawSpans.map((s) => s.spanId),
          spanTypes,
          projectId,
          { skipGeneration: options.skipGeneration }
        )
      : {};
  return assembleTranscriptTrajectory(steps, rendered);
};

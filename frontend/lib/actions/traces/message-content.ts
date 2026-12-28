import { z } from "zod/v4";

import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import { outputRowsOf, parseTrajectorySteps, type TrajectoryOutputRow } from "@/lib/traces/trajectory";

export const GetMessageContentSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The LLM span that wrote the message, or received it as input. */
  spanId: z.guid(),
  /** An input message's index; without it, the span's output. */
  position: z.coerce.number().int().min(0).optional(),
});

/** A message in full: the trajectory view's rows only carry the start of long ones. */
export interface MessageContent {
  text: string | null;
  reasoning: string | null;
  /** The arguments of its tool calls, in order. */
  calls: unknown[];
}

const OUTPUT_QUERY = `
  SELECT output
  FROM spans
  WHERE trace_id = {traceId: UUID} AND span_id = {spanId: UUID}
  LIMIT 1
`;

const INPUT_QUERY = `
  SELECT message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND span_id = {spanId: UUID} AND NOT is_output AND position = {position: UInt32}
  LIMIT 1
`;

export const getMessageContent = async (
  input: z.infer<typeof GetMessageContentSchema>,
  options: { actor?: SqlActor } = {}
): Promise<MessageContent> => {
  const { projectId, traceId, spanId, position } = GetMessageContentSchema.parse(input);
  let rows: TrajectoryOutputRow[];
  if (position === undefined) {
    const [span] = await executeQuery<{ output: string }>(
      { query: OUTPUT_QUERY, parameters: { traceId, spanId }, projectId },
      { actor: options.actor }
    );
    rows = outputRowsOf(spanId, span?.output ?? "");
  } else {
    const messages = await executeQuery<{ message: string }>(
      { query: INPUT_QUERY, parameters: { traceId, spanId, position }, projectId },
      { actor: options.actor }
    );
    rows = messages.map(({ message }) => ({ spanId, position, message }));
  }
  const [step] = parseTrajectorySteps(rows);
  return {
    text: step?.text ?? null,
    reasoning: step?.reasoning ?? null,
    calls: step?.toolCalls.map((call) => call.args) ?? [],
  };
};

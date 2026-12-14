import { z } from "zod/v4";

import { executeQuery } from "@/lib/actions/sql";

const GetTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
});

// The tab shows neither system prompts, tool definitions nor tool results. The role filter becomes the view's
// `roles` argument, so ClickHouse does not read their content either; tool results are often most of it.
const TRAJECTORY_QUERY = `
  SELECT span_id, is_output, position, role, message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND role IN ('user', 'assistant', 'other')
  ORDER BY message_index
`;

interface TrajectoryMessageRow {
  span_id: string;
  is_output: boolean;
  position: number;
  role: string;
  /** Raw JSON. */
  message: string;
}

/**
 * The trace's LLM messages, without the roles the tab hides, as a JSON array string of `trajectories` elements
 * (`[]` for a trace without LLM calls). Messages are spliced in unparsed: they can be megabytes, and the client
 * parses them anyway.
 */
export const getTrajectory = async (input: z.infer<typeof GetTrajectorySchema>): Promise<string> => {
  const { projectId, traceId } = GetTrajectorySchema.parse(input);
  const rows = await executeQuery<TrajectoryMessageRow>({
    query: TRAJECTORY_QUERY,
    parameters: { traceId },
    projectId,
  });
  const elements = rows.map(
    (r) =>
      `{"span_id":${JSON.stringify(r.span_id)},"is_output":${r.is_output === true},"position":${Number(r.position)},` +
      `"role":${JSON.stringify(r.role)},"message":${r.message}}`
  );
  return `[${elements.join(",")}]`;
};

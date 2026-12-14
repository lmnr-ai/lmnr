import { z } from "zod/v4";

import { executeQuery } from "@/lib/actions/sql";

const GetTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
});

// The tab shows neither system prompts, tool definitions nor tool results, and they are often most of the payload.
const TRAJECTORY_QUERY = `
  SELECT '[' || arrayStringConcat(
    arrayFilter(
      e -> JSONExtractString(e, 'role') NOT IN ('system', 'tool_definitions', 'tool'),
      JSONExtractArrayRaw(trajectory)
    ),
    ','
  ) || ']' AS trajectory
  FROM trajectories
  WHERE trace_id = {traceId: UUID}
`;

/**
 * The trace's LLM messages from the `trajectories` view as a JSON array string (`[]` for a trace without LLM
 * calls), without the roles the tab hides. Returned unparsed: it can be megabytes, and the client parses it anyway.
 */
export const getTrajectory = async (input: z.infer<typeof GetTrajectorySchema>): Promise<string> => {
  const { projectId, traceId } = GetTrajectorySchema.parse(input);
  const rows = await executeQuery<{ trajectory: string }>({
    query: TRAJECTORY_QUERY,
    parameters: { traceId },
    projectId,
  });
  return rows[0]?.trajectory ?? "[]";
};

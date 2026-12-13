import { z } from "zod/v4";

import { executeQuery } from "@/lib/actions/sql";

const GetTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
});

const TRAJECTORY_QUERY = `
  SELECT trajectory
  FROM trajectories
  WHERE trace_id = {traceId: UUID}
`;

/**
 * The trace's LLM messages from the `trajectories` view, as the view's JSON array string (`[]` for a trace without
 * LLM calls). Returned unparsed: it can be megabytes, and the client parses it anyway.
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

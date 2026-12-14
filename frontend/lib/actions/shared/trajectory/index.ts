import { eq } from "drizzle-orm";
import { type z } from "zod/v4";

import { SHARED_ACTOR } from "@/lib/actions/sql";
import { GetTranscriptTrajectorySchema, getTranscriptTrajectory } from "@/lib/actions/traces/trajectory";
import { NotFoundError } from "@/lib/api/errors";
import { db } from "@/lib/db/drizzle";
import { sharedTraces } from "@/lib/db/migrations/schema";
import { type TranscriptTrajectory } from "@/lib/traces/trajectory";

export const GetSharedTranscriptTrajectorySchema = GetTranscriptTrajectorySchema.omit({ projectId: true });

/**
 * The transcript's trajectory previews for a shared trace: the project comes from the share, reads run as the shared
 * actor, and, as for shared span previews, no rendering key is generated (no LLM calls for anonymous viewers).
 */
export const getSharedTranscriptTrajectory = async (
  input: z.infer<typeof GetSharedTranscriptTrajectorySchema>
): Promise<TranscriptTrajectory> => {
  const { traceId, llmSpans, toolSpans } = GetSharedTranscriptTrajectorySchema.parse(input);
  const sharedTrace = await db.query.sharedTraces.findFirst({ where: eq(sharedTraces.id, traceId) });
  if (!sharedTrace) throw new NotFoundError("No shared trace found.");

  return getTranscriptTrajectory(
    { projectId: sharedTrace.projectId, traceId, llmSpans, toolSpans },
    { skipGeneration: true, actor: SHARED_ACTOR }
  );
};

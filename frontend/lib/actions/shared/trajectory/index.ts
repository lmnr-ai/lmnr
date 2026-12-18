import { eq } from "drizzle-orm";
import { type z } from "zod/v4";

import { SHARED_ACTOR } from "@/lib/actions/sql";
import {
  GetTranscriptTrajectorySchema,
  getTranscriptTrajectory,
  getTrajectoryPreviews,
  GetTrajectoryPreviewsSchema,
  getTrajectoryView,
} from "@/lib/actions/traces/trajectory";
import { NotFoundError } from "@/lib/api/errors";
import { db } from "@/lib/db/drizzle";
import { sharedTraces } from "@/lib/db/migrations/schema";
import { type TranscriptTrajectory } from "@/lib/traces/trajectory";
import { type TrajectoryView } from "@/lib/traces/trajectory-view";

export const GetSharedTranscriptTrajectorySchema = GetTranscriptTrajectorySchema.omit({ projectId: true });

const sharedProjectId = async (traceId: string) => {
  const sharedTrace = await db.query.sharedTraces.findFirst({ where: eq(sharedTraces.id, traceId) });
  if (!sharedTrace) throw new NotFoundError("No shared trace found.");
  return sharedTrace.projectId;
};

/**
 * The transcript's trajectory previews for a shared trace: the project comes from the share, reads run as the shared
 * actor, and, as for shared span previews, no rendering key is generated (no LLM calls for anonymous viewers).
 */
export const getSharedTranscriptTrajectory = async (
  input: z.infer<typeof GetSharedTranscriptTrajectorySchema>
): Promise<TranscriptTrajectory> => {
  const { traceId, llmSpans, toolSpans } = GetSharedTranscriptTrajectorySchema.parse(input);
  return getTranscriptTrajectory(
    { projectId: await sharedProjectId(traceId), traceId, llmSpans, toolSpans },
    { skipGeneration: true, actor: SHARED_ACTOR }
  );
};

/** The trajectory view of a shared trace, read like its transcript previews. */
export const getSharedTrajectoryView = async (
  input: z.infer<typeof GetSharedTranscriptTrajectorySchema>
): Promise<TrajectoryView> => {
  const { traceId, llmSpans, toolSpans } = GetSharedTranscriptTrajectorySchema.parse(input);
  return getTrajectoryView(
    { projectId: await sharedProjectId(traceId), traceId, llmSpans, toolSpans },
    { actor: SHARED_ACTOR }
  );
};

/** The trajectory view's rendered text for a shared trace, read like its items. */
const GetSharedTrajectoryPreviewsSchema = GetTrajectoryPreviewsSchema.omit({ projectId: true });

export const getSharedTrajectoryPreviews = async (input: z.infer<typeof GetSharedTrajectoryPreviewsSchema>) => {
  const { traceId, steps } = GetSharedTrajectoryPreviewsSchema.parse(input);
  return getTrajectoryPreviews(
    { projectId: await sharedProjectId(traceId), traceId, steps },
    { skipGeneration: true, actor: SHARED_ACTOR }
  );
};

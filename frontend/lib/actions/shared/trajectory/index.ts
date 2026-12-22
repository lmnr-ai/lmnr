import { eq } from "drizzle-orm";
import { type z } from "zod/v4";

import { SHARED_ACTOR } from "@/lib/actions/sql";
import { getMessageContent, GetMessageContentSchema } from "@/lib/actions/traces/message-content";
import { getToolOutput, GetToolOutputSchema } from "@/lib/actions/traces/tool-output";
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

const GetSharedMessageContentSchema = GetMessageContentSchema.omit({ projectId: true });

/** A message of a shared trace in full, read like its items. */
export const getSharedMessageContent = async (input: z.infer<typeof GetSharedMessageContentSchema>) => {
  const { traceId, spanId, position } = GetSharedMessageContentSchema.parse(input);
  return getMessageContent(
    { projectId: await sharedProjectId(traceId), traceId, spanId, position },
    { actor: SHARED_ACTOR }
  );
};

const GetSharedToolOutputSchema = GetToolOutputSchema.omit({ projectId: true });

/** A tool call's output in a shared trace, read like its items. */
export const getSharedToolOutput = async (input: z.infer<typeof GetSharedToolOutputSchema>) => {
  const { traceId, spanId, callId } = GetSharedToolOutputSchema.parse(input);
  return getToolOutput({ projectId: await sharedProjectId(traceId), traceId, spanId, callId }, { actor: SHARED_ACTOR });
};

const GetSharedTrajectoryPreviewsSchema = GetTrajectoryPreviewsSchema.omit({ projectId: true });

/** The trajectory view's rendered text for a shared trace, read like its items. */
export const getSharedTrajectoryPreviews = async (input: z.infer<typeof GetSharedTrajectoryPreviewsSchema>) => {
  const { traceId, steps, promptHashes } = GetSharedTrajectoryPreviewsSchema.parse(input);
  return getTrajectoryPreviews(
    { projectId: await sharedProjectId(traceId), traceId, steps, promptHashes },
    { skipGeneration: true, actor: SHARED_ACTOR }
  );
};

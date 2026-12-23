import { eq } from "drizzle-orm";
import { type z } from "zod/v4";

import { SHARED_ACTOR } from "@/lib/actions/sql";
import { getMessageContent, GetMessageContentSchema } from "@/lib/actions/traces/message-content";
import { getToolOutput, GetToolOutputSchema } from "@/lib/actions/traces/tool-output";
import { GetTrajectoryViewSchema, getTrajectoryView } from "@/lib/actions/traces/trajectory";
import { NotFoundError } from "@/lib/api/errors";
import { db } from "@/lib/db/drizzle";
import { sharedTraces } from "@/lib/db/migrations/schema";
import { type TrajectoryView } from "@/lib/traces/trajectory-view";

export const GetSharedTrajectoryViewSchema = GetTrajectoryViewSchema.omit({ projectId: true });

const sharedProjectId = async (traceId: string) => {
  const sharedTrace = await db.query.sharedTraces.findFirst({ where: eq(sharedTraces.id, traceId) });
  if (!sharedTrace) throw new NotFoundError("No shared trace found.");
  return sharedTrace.projectId;
};

/** The trajectory view of a shared trace: the project comes from the share, and reads run as the shared actor. */
export const getSharedTrajectoryView = async (
  input: z.infer<typeof GetSharedTrajectoryViewSchema>
): Promise<TrajectoryView> => {
  const { traceId, llmSpans, toolSpans } = GetSharedTrajectoryViewSchema.parse(input);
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

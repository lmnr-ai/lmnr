import { getTranscriptTrajectory } from "@/lib/actions/traces/trajectory";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "trace view sub-request; the trace route records trace.view",
  apiHandler<{ projectId: string; traceId: string }>(async (req, ctx) => {
    const { projectId, traceId } = await ctx.params;
    const body = await req.json();
    return Response.json(await getTranscriptTrajectory({ ...body, projectId, traceId }));
  })
);

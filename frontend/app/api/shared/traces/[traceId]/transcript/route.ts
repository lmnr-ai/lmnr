import { getSharedTranscriptTrajectory } from "@/lib/actions/shared/trajectory";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "anonymous public-trace views are not audited",
  apiHandler<{ traceId: string }>(async (req, ctx) => {
    const { traceId } = await ctx.params;
    const body = await req.json();
    return Response.json(await getSharedTranscriptTrajectory({ ...body, traceId }));
  })
);

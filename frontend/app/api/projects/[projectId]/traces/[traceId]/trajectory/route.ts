import { getTrajectory } from "@/lib/actions/traces/trajectory";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";

export const GET = handlerNoAudit(
  "trace view sub-request; the trace route records trace.view",
  apiHandler<{ projectId: string; traceId: string }>(async (_req, ctx) => {
    const { projectId, traceId } = await ctx.params;
    const trajectory = await getTrajectory({ projectId, traceId });
    return new Response(trajectory, { headers: { "Content-Type": "application/json" } });
  })
);

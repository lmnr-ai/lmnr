import { getTracesClusters } from "@/lib/actions/traces/clusters";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "traces table sub-request; reads clusters for traces the page already loaded",
  apiHandler<{ projectId: string }>(async (req, ctx) => {
    const { projectId } = await ctx.params;
    const body = await req.json();
    return Response.json(await getTracesClusters({ ...body, projectId }));
  })
);

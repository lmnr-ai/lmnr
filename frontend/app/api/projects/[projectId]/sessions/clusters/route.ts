import { getSessionsClusters } from "@/lib/actions/sessions/clusters";
import { apiHandler } from "@/lib/api/api-handler";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "sessions table sub-request; reads clusters for sessions the page already loaded",
  apiHandler<{ projectId: string }>(async (req, ctx) => {
    const { projectId } = await ctx.params;
    const body = await req.json();
    return Response.json(await getSessionsClusters({ ...body, projectId }));
  })
);

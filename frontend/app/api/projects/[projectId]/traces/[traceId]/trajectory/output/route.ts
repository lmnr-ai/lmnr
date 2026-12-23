import { getToolOutput } from "@/lib/actions/traces/tool-output";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ projectId: string; traceId: string }>(async (req, ctx) => {
  const { projectId, traceId } = await ctx.params;
  const query = Object.fromEntries(req.nextUrl.searchParams);
  return Response.json(await getToolOutput({ ...query, projectId, traceId }));
});

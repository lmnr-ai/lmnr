import { getMessageContent } from "@/lib/actions/traces/message-content";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ projectId: string; traceId: string }>(async (req, ctx) => {
  const { projectId, traceId } = await ctx.params;
  const { spanId = "", ...query } = Object.fromEntries(req.nextUrl.searchParams);
  return Response.json(await getMessageContent({ ...query, spanId, projectId, traceId }));
});

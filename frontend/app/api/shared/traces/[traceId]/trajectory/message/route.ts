import { getSharedMessageContent } from "@/lib/actions/shared/trajectory";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ traceId: string }>(async (req, ctx) => {
  const { traceId } = await ctx.params;
  const { spanId = "", ...query } = Object.fromEntries(req.nextUrl.searchParams);
  return Response.json(await getSharedMessageContent({ ...query, spanId, traceId }));
});

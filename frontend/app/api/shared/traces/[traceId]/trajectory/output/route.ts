import { getSharedToolOutput } from "@/lib/actions/shared/trajectory";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ traceId: string }>(async (req, ctx) => {
  const { traceId } = await ctx.params;
  const query = Object.fromEntries(req.nextUrl.searchParams);
  return Response.json(await getSharedToolOutput({ ...query, traceId }));
});

import { getEvaluationGroups } from "@/lib/actions/evaluations";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ projectId: string }>(async (req, ctx) => {
  const { projectId } = await ctx.params;
  const params = req.nextUrl.searchParams;
  const groups = await getEvaluationGroups({
    timeZone: params.get("tz") ?? undefined,
    since: params.get("since") ?? undefined,
    projectId,
  });
  return Response.json(groups);
});

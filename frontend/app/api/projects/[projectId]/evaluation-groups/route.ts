import { getEvaluationGroups } from "@/lib/actions/evaluations";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ projectId: string }>(async (req, ctx) => {
  const { projectId } = await ctx.params;
  const groups = await getEvaluationGroups({
    dayStarts: req.nextUrl.searchParams.getAll("dayStart"),
    projectId,
  });
  return Response.json(groups);
});

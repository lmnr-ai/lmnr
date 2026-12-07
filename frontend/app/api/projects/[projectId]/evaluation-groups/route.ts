import { getEvaluationGroups } from "@/lib/actions/evaluations";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ projectId: string }>(async (req, ctx) => {
  const { projectId } = await ctx.params;
  const timeZone = req.nextUrl.searchParams.get("tz") ?? undefined;
  const groups = await getEvaluationGroups({ timeZone, projectId });
  return Response.json(groups);
});

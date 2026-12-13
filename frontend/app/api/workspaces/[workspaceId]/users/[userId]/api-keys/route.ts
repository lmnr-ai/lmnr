import { getUserApiKeysInWorkspace } from "@/lib/actions/project-api-keys";
import { apiHandler } from "@/lib/api/api-handler";

export const GET = apiHandler<{ workspaceId: string; userId: string }>(async (_req, ctx) => {
  const { workspaceId, userId } = await ctx.params;
  return Response.json(await getUserApiKeysInWorkspace({ workspaceId, userId }));
});

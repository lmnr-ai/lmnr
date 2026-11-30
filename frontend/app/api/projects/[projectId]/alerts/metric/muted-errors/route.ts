import { setErrorMuted } from "@/lib/actions/alerts/metric";
import { handlerWithAudit } from "@/lib/audit";

export const POST = handlerWithAudit<{ projectId: string }>(
  { resource: "alert", action: "update" },
  async (request, ctx, audit) => {
    const { projectId } = await ctx.params;
    const result = await setErrorMuted({ ...(await request.json()), projectId });
    // The target is an error group, which has no row to read a name from.
    await audit.target(result.fingerprint, { name: `Error group ${result.fingerprint}` });
    return Response.json(result);
  }
);

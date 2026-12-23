import { cancelAnalysis } from "@/lib/actions/sql/analysis";
import { handlerWithAudit } from "@/lib/audit";

// Stops a running `signal()` analysis: its queued runs are dropped, answers saved so far stay.
export const POST = handlerWithAudit<{ projectId: string; analysisId: string }>(
  { resource: "sql", action: "update", noTarget: true },
  async (_request, ctx, audit) => {
    const { projectId, analysisId } = await ctx.params;
    audit.set({ metadata: { analysisId } });

    return Response.json(await cancelAnalysis({ projectId, analysisId }));
  }
);

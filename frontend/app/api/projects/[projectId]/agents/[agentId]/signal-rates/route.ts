import { getAgentSignalRates } from "@/lib/actions/agents/signal-rates";
import { apiHandler } from "@/lib/api/api-handler";
import { NotFoundError } from "@/lib/api/errors";

export const GET = apiHandler<{ projectId: string; agentId: string }>(async (_req, ctx) => {
  const { projectId, agentId } = await ctx.params;
  const rates = await getAgentSignalRates({ projectId, agentId });
  if (!rates) throw new NotFoundError("Agent not found");
  return Response.json(rates);
});

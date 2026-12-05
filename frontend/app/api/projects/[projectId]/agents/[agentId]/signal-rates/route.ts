import { prettifyError } from "zod/v4";

import { getAgentSignalRates, GetAgentSignalRatesSchema } from "@/lib/actions/agents/signal-rates";
import { parseUrlParams } from "@/lib/actions/common/utils";
import { apiHandler } from "@/lib/api/api-handler";
import { NotFoundError } from "@/lib/api/errors";

export const GET = apiHandler<{ projectId: string; agentId: string }>(async (req, ctx) => {
  const { projectId, agentId } = await ctx.params;

  const parseResult = parseUrlParams(
    req.nextUrl.searchParams,
    GetAgentSignalRatesSchema.omit({ projectId: true, agentId: true })
  );
  if (!parseResult.success) {
    return Response.json({ error: prettifyError(parseResult.error) }, { status: 400 });
  }

  const rates = await getAgentSignalRates({ ...parseResult.data, projectId, agentId });
  if (!rates) throw new NotFoundError("Agent not found");
  return Response.json(rates);
});

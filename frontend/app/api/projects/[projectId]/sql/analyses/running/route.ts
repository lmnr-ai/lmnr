import { type NextRequest } from "next/server";

import { findRunningAnalysis } from "@/lib/actions/sql/analysis";
import { handlerNoAudit } from "@/lib/audit";

// POST because the query rides in the body. Running the query is what reads data, and that is audited.
export const POST = handlerNoAudit(
  "looks up a running analysis by its query; reads no trace data",
  async (request: NextRequest, { params }: { params: Promise<{ projectId: string }> }) => {
    const body = await request.json();
    const projectId = (await params).projectId;
    return Response.json(await findRunningAnalysis({ ...body, projectId }));
  }
);

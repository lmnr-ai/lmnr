import { type NextRequest } from "next/server";
import { prettifyError, ZodError } from "zod/v4";

import { jsonToSql } from "@/lib/actions/sql";
import { clientErrorMessage } from "@/lib/api/client-error";
import { handlerNoAudit } from "@/lib/audit";

export const POST = handlerNoAudit(
  "query builder conversion; reads no data",
  async (request: NextRequest, { params }: { params: Promise<{ projectId: string }> }) => {
    try {
      const body = await request.json();
      const projectId = (await params).projectId;

      const data = await jsonToSql({ ...body, projectId });

      return Response.json({ success: true, sql: data });
    } catch (error) {
      if (error instanceof ZodError) {
        return Response.json({ success: false, error: prettifyError(error) }, { status: 400 });
      }

      return Response.json(
        { success: false, error: clientErrorMessage(error, "Failed to convert JSON to SQL.") },
        { status: 500 }
      );
    }
  }
);

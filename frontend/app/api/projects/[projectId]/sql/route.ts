import { executeQueryWithTables } from "@/lib/actions/sql";
import { runAnalysisQuery } from "@/lib/actions/sql/analysis";
import { handlerWithAudit } from "@/lib/audit";

// The SQL editor, dashboards and custom columns. app-server stores the query text
// literal-stripped for hybrid workspaces.
export const POST = handlerWithAudit<{ projectId: string }>(
  { resource: "sql", action: "query", noTarget: true },
  async (request, ctx, audit) => {
    const body = await request.json();
    const projectId = (await ctx.params).projectId;
    audit.set({ metadata: { query: body?.query } });

    // Only the SQL editor asks: a query that calls `signal()` may analyze traces first.
    if (body?.signalAnalysis === "plan" || body?.signalAnalysis === "run") {
      return runAnalysisQuery({ ...body, projectId });
    }

    const { rows, tables } = await executeQueryWithTables({ ...body, projectId }, { userSql: true });
    audit.set({ metadata: { query: body?.query, tables } });

    return Response.json(rows);
  }
);

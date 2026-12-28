import { randomUUID } from "node:crypto";

import { z } from "zod/v4";

import { callAppServer, callAppServerWithResponseHeaders } from "@/lib/api/backend";
import { ApiError, UpstreamError } from "@/lib/api/errors";

import { resolveSqlActor, type SqlActor } from "./actor";
import { JsonToSqlResponseSchema, type QueryStructure, QueryStructureSchema, SqlToJsonResponseSchema } from "./types";

export { SHARED_ACTOR, type SqlActor } from "./actor";
export type { GenerationMode } from "./types";

const ExecuteQuerySchema = z.object({
  projectId: z.guid(),
  query: z.string().min(1, { error: "Query is required." }),
  parameters: z
    .looseObject({
      start_time: z.string().optional(),
      end_time: z.string().optional(),
      interval_unit: z.string().optional(),
    })
    .optional(),
});

type ExecuteQueryOptions = {
  actor?: SqlActor;
  /** The query holds SQL the reader wrote (SQL editor, chart, custom column), so they get ClickHouse's error for it. */
  userSql?: boolean;
};

/**
 * The actor is a separate argument, not part of the input schema, so route
 * handlers that spread a request body cannot let a client pick who they are.
 */
export const executeQuery = async <T extends object>(
  input: z.infer<typeof ExecuteQuerySchema>,
  options?: ExecuteQueryOptions
) => (await executeQueryWithTables<T>(input, options)).rows;

/** `executeQuery` that also returns the tables the query read, for a route's `sql.query` audit event. */
export const executeQueryWithTables = async <T extends object>(
  input: z.infer<typeof ExecuteQuerySchema>,
  options?: ExecuteQueryOptions
) => {
  const { parameters, query, projectId } = ExecuteQuerySchema.parse(input);
  const actor = await resolveSqlActor(options?.actor);

  const { data, headers } = await callAppServerWithResponseHeaders<T[]>(`/projects/${projectId}/sql/query`, {
    method: "POST",
    body: { query, parameters, actor },
  }).catch((error) => {
    throw options?.userSql ? showQueryError(error) : hideQueryError(error);
  });

  return { rows: data, tables: headers.get("x-laminar-sql-tables")?.split(",").filter(Boolean) ?? [] };
};

/** Newer ClickHouse versions answer in a format the app-server passes on as a 5xx, whose text would be hidden. */
const showQueryError = (error: unknown): unknown => (error instanceof UpstreamError ? new Error(error.message) : error);

/** ClickHouse's 400 for a query we built describes our SQL, and is usually a malformed id or filter in the request. */
const hideQueryError = (error: unknown): unknown => {
  if (!(error instanceof ApiError) || error.status !== 400) return error;
  const errorId = randomUUID();
  console.warn(`Query failed (${errorId})`, error.message);
  return new ApiError(`Invalid request: check its ids and filters (reference ${errorId})`, 400);
};

const SqlToJsonInputSchema = z.object({
  projectId: z.guid(),
  sql: z.string().min(1, { error: "SQL query is required." }),
});

export const sqlToJson = async (input: z.infer<typeof SqlToJsonInputSchema>): Promise<QueryStructure> => {
  const { sql, projectId } = SqlToJsonInputSchema.parse(input);

  const res = await callAppServer(`/projects/${projectId}/sql/to-json`, { method: "POST", body: { sql } });

  const parsed = SqlToJsonResponseSchema.parse(res);

  if (!parsed.queryStructure) {
    throw new Error(parsed.error || "Failed to convert SQL to JSON");
  }

  return parsed.queryStructure;
};

const JsonToSqlInputSchema = z.object({
  projectId: z.guid(),
  queryStructure: QueryStructureSchema,
});

export const jsonToSql = async (input: z.infer<typeof JsonToSqlInputSchema>): Promise<string> => {
  const { queryStructure, projectId } = JsonToSqlInputSchema.parse(input);

  const res = await callAppServer(`/projects/${projectId}/sql/from-json`, { method: "POST", body: { queryStructure } });

  const parsed = JsonToSqlResponseSchema.parse(res);

  if (!parsed.success || !parsed.sql) {
    throw new Error(parsed.error || "Failed to convert JSON to SQL");
  }

  return parsed.sql;
};

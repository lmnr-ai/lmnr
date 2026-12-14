import { ClickHouseError } from "@clickhouse/client";

/**
 * ClickHouse out of capacity rather than the query at fault: the server-wide or per-user memory limit (241), or too
 * many simultaneous queries (202). A per-query cap the caller set is its own doing. Mirrors `is_overload_exception`
 * in `app-server/src/sql/ch.rs`, which answers the SQL-engine path with the same 503.
 */
export const isClickHouseOverload = (error: unknown): boolean => {
  if (!(error instanceof ClickHouseError)) return false;
  if (error.code === "202") return true;
  if (error.code !== "241") return false;
  const head = error.message.slice(0, 80);
  return !head.includes("Query memory limit") && !head.includes("(for query)");
};

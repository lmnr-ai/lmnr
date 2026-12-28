import { ClickHouseError } from "@clickhouse/client";
import { DrizzleQueryError } from "drizzle-orm/errors";

import { UpstreamError } from "./errors";

/**
 * Database and app-server failures are written for us: they can quote our SQL, table names, parameters and versions.
 * Walks the `cause` chain, since callers wrap them.
 */
const isInternalFailure = (error: unknown): boolean => {
  for (let current = error, depth = 0; current != null && depth < 5; depth++) {
    if (
      current instanceof ClickHouseError ||
      current instanceof DrizzleQueryError ||
      current instanceof UpstreamError ||
      (current as { name?: unknown }).name === "PostgresError"
    ) {
      return true;
    }
    current = (current as { cause?: unknown }).cause;
  }
  return false;
};

/** The text of `error` a client may see: its message, or `fallback` for a database or app-server failure. */
export const clientErrorMessage = (error: unknown, fallback = "Internal server error"): string =>
  error instanceof Error && !isInternalFailure(error) ? error.message : fallback;

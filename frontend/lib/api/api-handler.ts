import * as Sentry from "@sentry/nextjs";
import { unstable_rethrow } from "next/navigation";
import { type NextRequest } from "next/server";
import { prettifyError, ZodError } from "zod/v4";

import { isClickHouseOverload } from "@/lib/clickhouse/errors";

import { clientErrorMessage } from "./client-error";
import { ApiError } from "./errors";

type RouteContext<P extends Record<string, string> = Record<string, string>> = {
  params: Promise<P>;
};

type RouteHandler<P extends Record<string, string>> = (req: NextRequest, ctx: RouteContext<P>) => Promise<Response>;

// Names a client disconnect surfaces under: `AbortError` from anything awaiting
// `req.signal` (fetch, the AI SDK), `ResponseAborted` from Next itself. Deliberately
// excludes the AI SDK's third abort name, `TimeoutError` — a timeout is a real
// server-side failure and must still reach Sentry.
const ABORT_ERROR_NAMES = new Set(["AbortError", "ResponseAborted"]);

// Walks the `cause` chain (like `unstable_rethrow` does) since a provider may
// re-throw the abort wrapped in its own error.
const isAbortError = (error: unknown): boolean => {
  for (let current = error, depth = 0; current != null && depth < 5; depth++) {
    const { name, cause } = current as { name?: unknown; cause?: unknown };
    if (typeof name === "string" && ABORT_ERROR_NAMES.has(name)) return true;
    current = cause;
  }
  return false;
};

/**
 * Wraps an `app/api/**` route handler and turns what it throws into the `{ error }` JSON every
 * caller (the UI's `fetchApi`, app-server's `next_api.rs`) reads: `ApiError` → its status,
 * `ZodError` → 400, ClickHouse out of capacity → 503, anything else → 500 and Sentry (the text of a
 * database or app-server failure stays there: `clientErrorMessage`).
 */
export const apiHandler =
  <P extends Record<string, string> = Record<string, string>>(handler: RouteHandler<P>): RouteHandler<P> =>
  async (req, ctx) => {
    try {
      return await handler(req, ctx);
    } catch (error) {
      // Must run first: re-throws Next.js control-flow errors (redirect, notFound, …).
      unstable_rethrow(error);

      // The caller hung up; nobody reads the response, so skip Sentry and answer 499.
      // Classified on the error rather than `req.signal.aborted` so a real failure
      // racing a disconnect is still captured.
      if (isAbortError(error)) {
        return new Response(null, { status: 499 });
      }

      if (error instanceof ApiError) {
        return Response.json({ error: error.message }, { status: error.status });
      }

      if (error instanceof ZodError) {
        return Response.json({ error: prettifyError(error) }, { status: 400 });
      }

      // A capacity signal, not a bug: logged like app-server does, kept out of Sentry.
      if (isClickHouseOverload(error)) {
        console.warn("ClickHouse is out of capacity", error);
        return Response.json({ error: "ClickHouse is busy, try again shortly" }, { status: 503 });
      }

      const errorId = Sentry.captureException(error, { tags: { source: "apiHandler" } });
      const message = clientErrorMessage(error);
      if (!(error instanceof Error) || message === error.message) {
        return Response.json({ error: message }, { status: 500 });
      }
      // The client gets an id instead of the text, to find it in Sentry and the logs.
      console.error(`Request failed (${errorId})`, error);
      return Response.json({ error: message, errorId }, { status: 500 });
    }
  };

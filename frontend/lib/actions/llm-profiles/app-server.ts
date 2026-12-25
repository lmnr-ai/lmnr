import { callAppServer } from "@/lib/api/backend";
import { UpstreamError } from "@/lib/api/errors";

/**
 * `callAppServer` for the profile routes. Their 5xx text is written for the user (`CrudError::Misconfigured` names the
 * setting to fix, anything unexpected is already generic), so it goes out instead of being hidden.
 */
export const callLlmProfiles = <T>(path: string, init: { method: string; body?: unknown }): Promise<T> =>
  callAppServer<T>(path, init).catch((error) => {
    throw error instanceof UpstreamError ? new Error(error.message) : error;
  });

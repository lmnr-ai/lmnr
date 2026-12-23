import { useEffect, useEffectEvent } from "react";

import { fetchApi } from "@/lib/api/fetch-api";

const CALLS_SIGNAL = /\bsignal\s*\(/i;

interface ResumeAnalysisOptions {
  projectId: string;
  templateId: string | undefined;
  getQuery: () => string | undefined;
  getParameters: () => Record<string, string | number>;
  /** Runs the query in `plan` mode, which attaches to the running analysis and starts nothing. */
  resume: () => void;
  /** A query is already running, so there is nothing to resume into. */
  isBusy: () => boolean;
}

/**
 * When a saved query opens while its `signal()` analysis still runs (the page was left or
 * reloaded), follows that analysis again: the bar, the rows so far, then the result. Not
 * `run`: if the analysis ends before the query reaches the server, `run` would start a new,
 * billed one without asking, while `plan` asks.
 */
export const useResumeAnalysis = ({
  projectId,
  templateId,
  getQuery,
  getParameters,
  resume,
  isBusy,
}: ResumeAnalysisOptions) => {
  // Effect events read the latest query and callbacks, so only opening another query looks again.
  const lookup = useEffectEvent(() => ({ query: getQuery()?.trim(), parameters: getParameters() }));
  const resumeIfIdle = useEffectEvent(() => {
    if (!isBusy()) resume();
  });

  useEffect(() => {
    const { query, parameters } = lookup();
    if (!templateId || !query || !CALLS_SIGNAL.test(query)) return;
    const controller = new AbortController();
    void fetchApi<{ analysis: { id: string } | null }>(`/api/projects/${projectId}/sql/analyses/running`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query, parameters }),
      signal: controller.signal,
    })
      // A failed lookup only means nothing resumes: Run still attaches.
      .then(({ data }) => {
        if (data?.analysis && !controller.signal.aborted) resumeIfIdle();
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [projectId, templateId]);
};

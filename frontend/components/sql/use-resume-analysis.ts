import { useEffect, useEffectEvent } from "react";

import { fetchApi } from "@/lib/api/fetch-api";
import { callsSignal } from "@/lib/sql/analysis-stream";

interface ResumeAnalysisOptions {
  projectId: string;
  templateId: string | undefined;
  getQuery: () => string | undefined;
  getParameters: () => Record<string, string | number>;
  /** Runs the query in `plan` mode, which attaches to the running analysis and starts nothing. */
  resume: () => void;
  /** A query is already running, so there is nothing to resume into. */
  isBusy: () => boolean;
  /** Runs started on the page: one started after the lookup supersedes it. */
  getRunCount: () => number;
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
  getRunCount,
}: ResumeAnalysisOptions) => {
  // Effect events read the latest query and callbacks, so only opening another query looks again.
  const snapshot = useEffectEvent(() => ({
    query: getQuery()?.trim(),
    parameters: getParameters(),
    runs: getRunCount(),
  }));
  // Resumes only the query that was looked up: an edit, or a run started meanwhile, means the
  // user moved on, and `resume` runs whatever the editor holds now.
  const resumeIfUnchanged = useEffectEvent((looked: ReturnType<typeof snapshot>) => {
    const now = snapshot();
    const unchanged =
      now.query === looked.query &&
      now.runs === looked.runs &&
      JSON.stringify(now.parameters) === JSON.stringify(looked.parameters);
    if (unchanged && !isBusy()) resume();
  });

  useEffect(() => {
    const looked = snapshot();
    const { query, parameters } = looked;
    if (!templateId || !query || !callsSignal(query)) return;
    const controller = new AbortController();
    void fetchApi<{ analysis: { id: string } | null }>(`/api/projects/${projectId}/sql/analyses/running`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query, parameters }),
      signal: controller.signal,
    })
      // A failed lookup only means nothing resumes: Run still attaches.
      .then(({ data }) => {
        if (data?.analysis && !controller.signal.aborted) resumeIfUnchanged(looked);
      })
      .catch(() => undefined);
    return () => controller.abort();
  }, [projectId, templateId]);
};

// Free of server-only imports so the run's ordering is unit-testable; `report.ts` wires in the agent.
//
// A cluster's events reach the agent's `signal_events` view only once `clusters_dict` has reloaded with the
// cluster (LIFETIME 30-60s, `instrumentation.ts`). A report requested the moment clustering creates the cluster
// would otherwise find it empty and describe nothing.

/** Covers one `clusters_dict` reload (MAX 60s) plus its load, with margin for a slower hand-made Cloud dict. */
export const NEW_CLUSTER_DELAY_MS = 2 * 60_000;

export type ReportOutcome = { report: string } | { error: string };

export interface ReportRun {
  /** Gets what the delay left of `budgetMs`. */
  runAgent: (timeoutMs: number) => Promise<{ answer: string; error?: string }>;
  /** Budget for the delay and the agent together. */
  budgetMs: number;
  /** Sleeps this long before the agent starts. */
  delayMs: number;
  sleep?: (ms: number) => Promise<void>;
}

const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** Starts the agent after `delayMs`, and fails the run when the agent ends without a report. */
export const reportAfterDelay = async ({
  runAgent,
  budgetMs,
  delayMs,
  sleep = wait,
}: ReportRun): Promise<ReportOutcome> => {
  if (delayMs > 0) await sleep(delayMs);
  const { answer, error } = await runAgent(budgetMs - delayMs);
  if (error) return { error };
  if (!answer.trim()) return { error: "The agent finished without a report" };
  return { report: answer };
};

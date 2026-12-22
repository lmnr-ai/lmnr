export const DAYS_PER_MONTH = 30;

export interface BillInputs {
  tracesPerDay: number;
  turnsPerRun: number;
  teamSize: number;
  /** Minimum days full traces must stay available; every vendor is held to it. */
  retentionDays: number;
  systemPromptTokens: number;
  newTokensPerTurn: number;
  toolCallsPerTurn: number;
  scoresPerTrace: number;
  signalCoveragePct: number;
  signalsPerTrace: number;
}

// One trace = one agent run. Defaults put a run at ~6.5K tokens, ~18 KB billed
// on Laminar: a short agent run.
export const DEFAULT_INPUTS: BillInputs = {
  tracesPerDay: 10_000,
  turnsPerRun: 4,
  teamSize: 5,
  retentionDays: 30,
  systemPromptTokens: 1_000,
  newTokensPerTurn: 250,
  toolCallsPerTurn: 1,
  scoresPerTrace: 0,
  signalCoveragePct: 0,
  signalsPerTrace: 1,
};

/** What a run is made of. Each vendor turns these into its own billing unit. */
export interface Usage {
  tracesPerMonth: number;
  /** Sum of all LLM tokens in a run, re-sent history included (the pricing page's unit). */
  tokensPerRun: number;
  llmCallsPerTrace: number;
  toolCallsPerTrace: number;
  scoresPerTrace: number;
  teamSize: number;
  retentionDays: number;
}

/** Turn k sends the system prompt plus k turns of history, so history is
 *  re-sent k(k+1)/2 times across a run. */
export const tokensPerRun = (i: Pick<BillInputs, "turnsPerRun" | "systemPromptTokens" | "newTokensPerTurn">): number =>
  i.turnsPerRun * i.systemPromptTokens + (i.newTokensPerTurn * i.turnsPerRun * (i.turnsPerRun + 1)) / 2;

export const deriveUsage = (i: BillInputs): Usage => ({
  tracesPerMonth: i.tracesPerDay * DAYS_PER_MONTH,
  tokensPerRun: tokensPerRun(i),
  llmCallsPerTrace: i.turnsPerRun,
  toolCallsPerTrace: i.turnsPerRun * i.toolCallsPerTurn,
  scoresPerTrace: i.scoresPerTrace,
  teamSize: i.teamSize,
  retentionDays: i.retentionDays,
});

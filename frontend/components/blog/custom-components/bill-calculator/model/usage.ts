import { estimatedStoredBytesPerRun } from "@/components/landing/pricing/storage-estimate";

export const DAYS_PER_MONTH = 30;

export interface BillInputs {
  tracesPerDay: number;
  turnsPerRun: number;
  teamSize: number;
  systemPromptTokens: number;
  newTokensPerTurn: number;
  toolCallsPerTurn: number;
  /** Bytes a platform without deduplication logs per LLM token. */
  bytesPerToken: number;
  scoresPerTrace: number;
  signalCoveragePct: number;
  signalsPerTrace: number;
}

// Laminar's own stored bytes per token on the shortest sampled run, where
// deduplication has almost nothing to remove: what a span logger writes.
const LOGGED_BYTES_PER_TOKEN = Math.round(estimatedStoredBytesPerRun(1_000) / 100) / 10;

// One trace = one agent run. Defaults put a run at ~6.5K tokens, ~18 KB billed:
// a short agent run.
export const DEFAULT_INPUTS: BillInputs = {
  tracesPerDay: 1_000,
  turnsPerRun: 4,
  teamSize: 5,
  systemPromptTokens: 1_000,
  newTokensPerTurn: 250,
  toolCallsPerTurn: 1,
  bytesPerToken: LOGGED_BYTES_PER_TOKEN,
  scoresPerTrace: 0,
  signalCoveragePct: 0,
  signalsPerTrace: 1,
};

export interface Usage {
  tracesPerMonth: number;
  /** Sum of all LLM tokens in a run, re-sent history included (the pricing page's unit). */
  tokensPerRun: number;
  /** LLM spans plus tool spans; the trace itself is not counted. */
  spansPerTrace: number;
  spansPerMonth: number;
  loggedBytesPerTrace: number;
  loggedGBPerMonth: number;
  scoresPerMonth: number;
  teamSize: number;
}

/** Turn k sends the system prompt plus k turns of history, so history is
 *  re-sent k(k+1)/2 times across a run. */
export const tokensPerRun = (i: Pick<BillInputs, "turnsPerRun" | "systemPromptTokens" | "newTokensPerTurn">): number =>
  i.turnsPerRun * i.systemPromptTokens + (i.newTokensPerTurn * i.turnsPerRun * (i.turnsPerRun + 1)) / 2;

export const deriveUsage = (i: BillInputs): Usage => {
  const tracesPerMonth = i.tracesPerDay * DAYS_PER_MONTH;
  const tokens = tokensPerRun(i);
  const spansPerTrace = i.turnsPerRun * (1 + i.toolCallsPerTurn);
  const loggedBytesPerTrace = tokens * i.bytesPerToken;
  return {
    tracesPerMonth,
    tokensPerRun: tokens,
    spansPerTrace,
    spansPerMonth: tracesPerMonth * spansPerTrace,
    loggedBytesPerTrace,
    loggedGBPerMonth: (tracesPerMonth * loggedBytesPerTrace) / 1e9,
    scoresPerMonth: tracesPerMonth * i.scoresPerTrace,
    teamSize: i.teamSize,
  };
};

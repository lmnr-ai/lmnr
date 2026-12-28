interface StorageEstimate {
  agentTokens: number;
  storedBytes: number;
}

// Stored bytes per run sampled from the previous fit:
//   bytesPerToken = 2.548 * exp(-0.002661 * agentTokens / 1_000) + 0.2221
//   storedBytes = agentTokens * bytesPerToken
// The sampled 1M value was 400,150 bytes, below the 500K bucket's 447,826.
// Clamp it to 447,826 so estimated storage never falls as agent tokens rise.
const STORAGE_ESTIMATES: readonly StorageEstimate[] = [
  { agentTokens: 1_000, storedBytes: 2_763 },
  { agentTokens: 2_500, storedBytes: 6_883 },
  { agentTokens: 5_000, storedBytes: 13_682 },
  { agentTokens: 10_000, storedBytes: 27_032 },
  { agentTokens: 25_000, storedBytes: 65_153 },
  { agentTokens: 50_000, storedBytes: 122_634 },
  { agentTokens: 100_000, storedBytes: 217_479 },
  { agentTokens: 250_000, storedBytes: 383_035 },
  { agentTokens: 500_000, storedBytes: 447_826 },
  { agentTokens: 1_000_000, storedBytes: 447_826 },
];

const LAST_ESTIMATE = STORAGE_ESTIMATES[STORAGE_ESTIMATES.length - 1];

// Linear between samples, clamped at the top. Below the first sample, bytes
// scale with tokens: short runs have nothing to deduplicate. The pricing page
// slider only lands on sampled token counts; the article bill calculator derives
// counts that fall between or below them.
export function estimatedStoredBytesPerRun(tokensPerRun: number): number {
  const first = STORAGE_ESTIMATES[0];
  if (tokensPerRun <= first.agentTokens) return (Math.max(0, tokensPerRun) * first.storedBytes) / first.agentTokens;
  for (let i = 1; i < STORAGE_ESTIMATES.length; i++) {
    const lo = STORAGE_ESTIMATES[i - 1];
    const hi = STORAGE_ESTIMATES[i];
    if (tokensPerRun <= hi.agentTokens) {
      const t = (tokensPerRun - lo.agentTokens) / (hi.agentTokens - lo.agentTokens);
      return lo.storedBytes + t * (hi.storedBytes - lo.storedBytes);
    }
  }
  return LAST_ESTIMATE.storedBytes;
}

/** Token count past which the estimate stops growing (the clamp above), so
 *  longer runs are underestimated. */
export const STORAGE_ESTIMATE_FLAT_FROM_TOKENS =
  STORAGE_ESTIMATES.find((e) => e.storedBytes === LAST_ESTIMATE.storedBytes)?.agentTokens ?? LAST_ESTIMATE.agentTokens;

export function estimateDataGB(runs: number, tokensPerRun: number): number {
  return (runs * estimatedStoredBytesPerRun(tokensPerRun)) / 1_000_000_000;
}

// Recharts' `tickCount` (its getFormatStep): exactly `count` ticks from zero, the step rounded up to a
// multiple of 0.05 × 10^k (0.1 × 10^k for single-digit steps). d3's `ticks(count)` is only a hint.
export const fixedCountTicks = (max: number, count: number): number[] => {
  const raw = max / (count - 1);
  const digits = Math.floor(Math.log10(raw)) + 1;
  const magnitude = 10 ** digits;
  const increment = digits === 1 ? 0.1 : 0.05;
  const step = Math.ceil(Number((raw / magnitude / increment).toPrecision(12))) * increment * magnitude;
  return Array.from({ length: count }, (_, i) => Number((i * step).toPrecision(12)));
};

const SEC = 1000;
const MIN = 60 * SEC;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

const DURATION_STEPS_MS = [
  ...[1, 2, 5, 10, 20, 50, 100, 200, 500],
  ...[1, 2, 5, 10, 15, 30].map((n) => n * SEC),
  ...[1, 2, 5, 10, 15, 30].map((n) => n * MIN),
  ...[1, 2, 3, 6, 12].map((n) => n * HOUR),
  ...[1, 2, 7].map((n) => n * DAY),
];

// 1, 2 or 5 × 10^k, the smallest one ≥ `raw`.
const niceStep = (raw: number) => {
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  return [1, 2, 5, 10].map((m) => m * magnitude).find((step) => step >= raw * (1 - 1e-9))!;
};

const ticksFor = (maxMs: number, step: number) => {
  const intervals = Math.max(1, Math.ceil(Number((maxMs / step).toPrecision(12))));
  return Array.from({ length: intervals + 1 }, (_, i) => Number((i * step).toPrecision(12)));
};

// Auto durations print a minute or more as "<big> <small>" pairs ("1m 30s"); a tick that's a whole
// minute, hour or day prints as one unit. Under a minute every value is one unit ("850ms", "1.5s").
const isOneUnit = (ms: number) => {
  const unit = ms >= DAY ? DAY : ms >= HOUR ? HOUR : ms >= MIN ? MIN : 0;
  return unit === 0 || ms % unit === 0;
};

/**
 * Y ticks in ms for an auto-unit duration axis: at most `count`, from zero, each a whole number of
 * the unit it prints in ("15m, 30m, 45m, 1h"), never a mixed one ("45s, 1m 30s").
 */
export const durationTicks = (maxMs: number, count: number): number[] => {
  const raw = maxMs / (count - 1);
  if (raw < 1) return ticksFor(maxMs, niceStep(raw));
  for (const step of DURATION_STEPS_MS) {
    if (step < raw) continue;
    const ticks = ticksFor(maxMs, step);
    if (ticks.every(isOneUnit)) return ticks;
  }
  return ticksFor(maxMs, niceStep(raw / DAY) * DAY);
};

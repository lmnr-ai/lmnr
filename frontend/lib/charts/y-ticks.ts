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

const MIN = 60;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

// Round durations in seconds, from 1ms to a week.
const DURATION_STEPS = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30].concat(
  [1, 2, 5, 10, 15, 30].map((n) => n * MIN),
  [1, 2, 3, 6, 12].map((n) => n * HOUR),
  [1, 2, 7].map((n) => n * DAY)
);

// From a minute up, durations print as pairs ("1m 30s") unless on a whole minute, hour or day.
const isOneUnit = (secs: number) => secs < MIN || secs % (secs >= DAY ? DAY : secs >= HOUR ? HOUR : MIN) === 0;

const ticksFor = (max: number, step: number) => {
  const intervals = Math.max(1, Math.ceil(Number((max / step).toPrecision(12))));
  return Array.from({ length: intervals + 1 }, (_, i) => Number((i * step).toPrecision(12)));
};

/** Y ticks for a duration axis (seconds): at most `count` from zero, each one unit ("15m, 30m, 45m, 1h"). */
export const durationTicks = (max: number, count: number): number[] => {
  for (const step of DURATION_STEPS) {
    if (Math.ceil(Number((max / step).toPrecision(12))) >= count) continue;
    const ticks = ticksFor(max, step);
    if (ticks.every(isOneUnit)) return ticks;
  }
  // Past the longest step: whole days.
  return ticksFor(max, Math.ceil(max / (count - 1) / DAY) * DAY);
};

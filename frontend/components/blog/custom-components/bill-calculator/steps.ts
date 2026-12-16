// Slider scales for the three main inputs. Each default in DEFAULT_INPUTS must be
// one of its scale's steps.
export const TRACES_PER_DAY_STEPS = [
  10, 25, 50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000,
];
export const TURNS_PER_RUN_STEPS = [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 20, 25, 30, 40, 50, 75, 100];
export const TEAM_SIZE_STEPS = [1, 2, 3, 4, 5, 6, 8, 10, 12, 15, 20, 25, 30, 40, 50, 75, 100];

/** Nearest step at or below the value, so a scale always has a thumb position. */
export const stepIndex = (steps: number[], value: number): number => {
  const i = steps.findLastIndex((s) => s <= value);
  return Math.max(0, i);
};

export const formatKB = (bytes: number): string =>
  bytes >= 1_000_000 ? `${+(bytes / 1_000_000).toFixed(1)} MB` : `${Math.round(bytes / 1_000)} KB`;

/** Fixed locale and UTC so server and client render the same string. */
export const formatDate = (isoDate: string): string =>
  new Date(`${isoDate}T00:00:00Z`).toLocaleDateString("en-US", {
    year: "numeric",
    month: "long",
    day: "numeric",
    timeZone: "UTC",
  });

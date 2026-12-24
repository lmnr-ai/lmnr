/** Day key for every day before the recent ones; the groups API merges them into one bucket. */
export const OLDER_SECTION = "older";

/** Sorts `YYYY-MM-DD` day keys latest first, with `OLDER_SECTION` last. */
export const compareDaysDesc = (a: string, b: string): number => {
  const rank = (day: string) => (day === OLDER_SECTION ? "" : day);
  return rank(a) < rank(b) ? 1 : rank(a) > rank(b) ? -1 : 0;
};

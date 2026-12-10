// Export-only JSON parse: fall back to the raw string only when parsing fails,
// so a valid JSON `null` stays null instead of becoming the string "null".
// tryParseJson cannot distinguish those cases (null for both), and its
// contract must stay unchanged for other callers.
export const parseOrRawForExport = (value: string): unknown => {
  try {
    return JSON.parse(value);
  } catch {
    return value;
  }
};

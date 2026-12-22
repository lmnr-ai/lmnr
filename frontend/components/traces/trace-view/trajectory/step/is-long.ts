const LIMITS = {
  // About four lines of prose.
  thinking: { chars: 400, lines: 5 },
  tool: { chars: 500, lines: 12 },
};

/** Whether an opened text needs its own "Show less": a short one folds with its row's icon, which is still on screen. */
export const isLong = (text: string, kind: keyof typeof LIMITS) => {
  const { chars, lines } = LIMITS[kind];
  return text.length > chars || text.split("\n", lines + 1).length > lines;
};

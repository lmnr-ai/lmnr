/** A signal's citation of a trajectory element: `<agent>/<step>` or `<agent>/system`, then the cited part. */
const TRAJECTORY_REF = /^[0-9a-f]{6}(?:-\d+)?\/(system|\d+)((?:\/[A-Za-z0-9_:-]+)*)$/i;

const PART_LABELS: Record<string, string> = {
  reasoning: "reasoning",
  message: "message",
  tool: "tool calls",
  user: "user message",
  observation: "tool result",
};

/**
 * Chip label for a signal event link labelled with a trajectory citation id (`d1914a/5/message`), or null for any
 * other label. The span's name stands in for the step number when the span is known.
 */
export const trajectoryRefLabel = (label: string, spanName?: string): string | null => {
  const match = TRAJECTORY_REF.exec(label.trim());
  if (!match) return null;
  const [, step, rest] = match;
  if (step.toLowerCase() === "system") return "System prompt";

  const [first, second] = rest.split("/").filter(Boolean);
  let part: string | undefined;
  if (first !== undefined) {
    // `<k>` is one action of the step; `<k>/observation` its result, `<k>/<arg>` one of its arguments.
    if (/^\d+$/.test(first)) part = second === "observation" ? "tool result" : "tool call";
    else part = PART_LABELS[first.toLowerCase()] ?? first;
  }
  const base = spanName ?? `Step ${step}`;
  return part ? `${base} · ${part}` : base;
};

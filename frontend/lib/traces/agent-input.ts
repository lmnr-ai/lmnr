/**
 * Display text for a trace's `agent_input`. Plain text is stored as itself; rows ingested before
 * that change (and non-string inputs) hold JSON, so a JSON string is unwrapped and anything else
 * is shown as compact JSON. `null` and `{}` count as no input.
 */
export function agentInputText(raw: unknown): string {
  if (typeof raw !== "string" || raw === "") return "";
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed === "string") return parsed;
    const isEmptyObject =
      typeof parsed === "object" && parsed !== null && !Array.isArray(parsed) && Object.keys(parsed).length === 0;
    return parsed == null || isEmptyObject ? "" : JSON.stringify(parsed);
  } catch {
    return raw;
  }
}

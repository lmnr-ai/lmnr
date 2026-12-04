import { type AgentVersionItem } from "@/lib/actions/agents";

import { diffTools, type ToolChangeStatus } from "./tools-diff/utils";

/** Chart range when the URL has none: last 7 days. */
export const DEFAULT_PAST_HOURS = "168";

export function agentDisplayName(name: string | null): string {
  return name ?? "Unnamed agent";
}

// One lightness and mid chroma, hues spread so consecutive versions differ; no pure red or yellow.
const VERSION_PALETTE = [
  "oklch(0.74 0.13 250)",
  "oklch(0.78 0.12 185)",
  "oklch(0.8 0.13 75)",
  "oklch(0.73 0.14 305)",
  "oklch(0.78 0.13 140)",
  "oklch(0.74 0.13 30)",
];

/** Same neutral as unclustered signal events: the absence of a version, not another version. */
export const UNVERSIONED_COLOR = "var(--unclustered)";

export function versionColor(versionNumber: number): string {
  return VERSION_PALETTE[(versionNumber - 1) % VERSION_PALETTE.length];
}

const TOOL_VERBS: Record<ToolChangeStatus, string> = { added: "added", modified: "updated", removed: "removed" };

/** A summary is prose with tool pills: plain text, or a tool name with its change. */
export type SummarySegment = string | { tool: string; status: ToolChangeStatus };

/** Joins phrases as "a, b and c". */
function joinWithAnd(items: SummarySegment[][]): SummarySegment[] {
  return items.flatMap((item, i) => [...(i === 0 ? [] : [i === items.length - 1 ? " and " : ", "]), ...item]);
}

function toolsPhrase(names: string[], status: ToolChangeStatus): SummarySegment[] {
  const verb = TOOL_VERBS[status];
  if (names.length > 3) return [`${names.length} tools were ${verb}`];
  const pills = joinWithAnd(names.map((tool) => [{ tool, status }]));
  return ["the ", ...pills, names.length === 1 ? ` tool was ${verb}` : ` tools were ${verb}`];
}

/** e.g. "System prompt changed and the [+ Bash] tool was added". */
export function changeSummary(version: AgentVersionItem, previous?: AgentVersionItem): SummarySegment[] {
  if (!previous) return ["Initial version"];

  const phrases: SummarySegment[][] = [];
  if (version.systemPrompt !== previous.systemPrompt) phrases.push(["System prompt changed"]);
  if (version.toolDefinitions !== previous.toolDefinitions) {
    const { changes } = diffTools(previous.toolDefinitions, version.toolDefinitions);
    for (const status of ["added", "modified", "removed"] as const) {
      const names = changes.filter((c) => c.status === status).map((c) => c.name);
      if (names.length > 0) phrases.push(toolsPhrase(names, status));
    }
  }
  if (phrases.length === 0) return ["No changes"];

  const [first, ...rest] = joinWithAnd(phrases);
  return [typeof first === "string" ? first.charAt(0).toUpperCase() + first.slice(1) : first, ...rest];
}

/** The verified source's summary, else the {@link changeSummary}. */
export function versionTitle(version: AgentVersionItem, previous?: AgentVersionItem): SummarySegment[] {
  const { source } = version;
  if (source?.status === "verified" && source.summary) return [source.summary];
  return changeSummary(version, previous);
}

import { resolveTraceSearch } from "@/lib/actions/traces/ai-search";
import { getTimeRange } from "@/lib/clickhouse/utils";

interface SessionSearchInput {
  projectId: string;
  search?: string | null;
  searchMode?: "text" | "ai";
  searchIn: string[];
  pastHours?: string;
  startTime?: string;
  endTime?: string;
}

/**
 * Trace ids that match the full-text or AI search; sessions are then narrowed to those traces.
 * `noMatches` means a search ran and found nothing, so callers can short-circuit.
 */
export async function resolveSessionSearch({
  projectId,
  search,
  searchMode,
  searchIn,
  pastHours,
  startTime,
  endTime,
}: SessionSearchInput): Promise<{ traceIds: string[]; noMatches: boolean }> {
  const { traceIds, noMatches } = await resolveTraceSearch({
    projectId,
    search,
    searchMode,
    searchIn,
    timeRange: getTimeRange(pastHours, startTime, endTime),
  });
  return { traceIds, noMatches };
}

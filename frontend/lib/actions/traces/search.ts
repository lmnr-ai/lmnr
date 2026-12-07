import { resolveSqlActor } from "@/lib/actions/sql/actor";
import { callAppServer } from "@/lib/api/backend";
import { type SpanSearchType } from "@/lib/clickhouse/types";
import { type TimeRange } from "@/lib/clickhouse/utils";

export interface SnippetInfo {
  text: string;
  highlight: [number, number];
}

export interface SpanSearchHit {
  trace_id: string;
  span_id: string;
  input_snippet?: SnippetInfo;
  output_snippet?: SnippetInfo;
  attributes_snippet?: SnippetInfo;
}

export const timeRangeToIso = (timeRange?: TimeRange): { startTime?: string; endTime?: string } => {
  if (timeRange && "start" in timeRange && "end" in timeRange) {
    return { startTime: timeRange.start.toISOString(), endTime: timeRange.end.toISOString() };
  }
  if (timeRange && "pastHours" in timeRange) {
    const end = new Date();
    const start = new Date(end.getTime() - timeRange.pastHours * 60 * 60 * 1000);
    return { startTime: start.toISOString(), endTime: end.toISOString() };
  }
  return {};
};

export const searchSpans = async ({
  projectId,
  traceIds,
  searchQuery,
  timeRange,
  searchType,
  getSnippets,
}: {
  projectId: string;
  /** Optional trace-id filter. Omit for project-wide search. */
  traceIds?: string[];
  searchQuery: string;
  timeRange?: TimeRange;
  searchType?: SpanSearchType[];
  getSnippets?: boolean;
}): Promise<SpanSearchHit[]> => {
  const trimmedQuery = searchQuery.trim();
  if (!trimmedQuery) {
    return [];
  }

  const { startTime, endTime } = timeRangeToIso(timeRange);

  const body = {
    traceIds: traceIds,
    searchQuery: trimmedQuery,
    startTime,
    endTime,
    searchIn: searchType?.map((t) => t.toString()),
    getSnippets: getSnippets ?? false,
    // Pagination is currently disabled (defaults on app-server side): API paginates by traces, search engine by spans
    limit: 0,
    offset: 0,
    // Server session, never a caller argument: app-server withholds snippets under a masking policy.
    actor: await resolveSqlActor(),
  };

  try {
    return await callAppServer<SpanSearchHit[]>(`/projects/${projectId}/spans/search`, { method: "POST", body });
  } catch (error) {
    console.error("searchSpans error", error);
    return [];
  }
};

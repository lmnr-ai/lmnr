import { resolveSqlActor } from "@/lib/actions/sql/actor";
import { searchSpans, type SpanSearchHit, timeRangeToIso } from "@/lib/actions/traces/search";
import { callAppServer } from "@/lib/api/backend";
import { type SpanSearchType } from "@/lib/clickhouse/types";
import { type TimeRange } from "@/lib/clickhouse/utils";

// A trace matches when its best step reaches this confidence. App-server
// calibrates confidence so 0.5 is the same bar SQL `ask(...) > 0.5` uses.
export const AI_SEARCH_MIN_CONFIDENCE = 0.5;

export interface AiSearchMatch {
  traceId: string;
  // The session id, or the trace id when the trace has no session.
  sessionId: string;
  spanId: string;
  confidence: number;
  similarity: number;
  // Rendered text of the best-matching step; withheld under PII masking.
  step?: string | null;
}

// Best first. Throws when AI search is unavailable so the table shows why,
// instead of an empty result that reads as "no matches".
export const aiSearchTraces = async ({
  projectId,
  query,
  timeRange,
  includeSteps,
}: {
  projectId: string;
  query: string;
  timeRange?: TimeRange;
  includeSteps?: boolean;
}): Promise<AiSearchMatch[]> => {
  const trimmed = query.trim();
  if (!trimmed) return [];
  const { matches } = await callAppServer<{ matches: AiSearchMatch[] }>(`/projects/${projectId}/ai-search`, {
    method: "POST",
    body: {
      query: trimmed,
      ...timeRangeToIso(timeRange),
      minConfidence: AI_SEARCH_MIN_CONFIDENCE,
      includeSteps: includeSteps ?? false,
      actor: await resolveSqlActor(),
    },
  });
  return matches;
};

export interface TraceSearchResult {
  // Matching trace ids, best first; empty when no search ran.
  traceIds: string[];
  // A search ran and found nothing, so callers can short-circuit.
  noMatches: boolean;
  spanHits: SpanSearchHit[];
  aiMatches: AiSearchMatch[];
}

// Runs the free-text search of the traces / sessions tables in either mode.
export const resolveTraceSearch = async ({
  projectId,
  search,
  searchMode,
  searchIn,
  timeRange,
  getSnippets,
}: {
  projectId: string;
  search?: string | null;
  searchMode?: "text" | "ai";
  searchIn: string[];
  timeRange?: TimeRange;
  getSnippets?: boolean;
}): Promise<TraceSearchResult> => {
  if (!search) return { traceIds: [], noMatches: false, spanHits: [], aiMatches: [] };

  if (searchMode === "ai") {
    const aiMatches = await aiSearchTraces({ projectId, query: search, timeRange, includeSteps: getSnippets });
    const traceIds = aiMatches.map((m) => m.traceId);
    return { traceIds, noMatches: traceIds.length === 0, spanHits: [], aiMatches };
  }

  const spanHits = await searchSpans({
    projectId,
    searchQuery: search,
    timeRange,
    searchType: searchIn as SpanSearchType[],
    getSnippets,
  });
  const traceIds = [...new Set(spanHits.map((hit) => hit.trace_id))];
  return { traceIds, noMatches: traceIds.length === 0, spanHits, aiMatches: [] };
};

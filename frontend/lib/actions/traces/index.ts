import { compact } from "lodash";
import { z } from "zod/v4";

import { type Filter } from "@/lib/actions/common/filters";
import { PaginationFiltersSchema, TimeRangeSchema } from "@/lib/actions/common/types";
import { executeQuery } from "@/lib/actions/sql";
import { resolveTraceSearch } from "@/lib/actions/traces/ai-search";
import { type SpanSearchHit } from "@/lib/actions/traces/search";
import {
  buildTracesCountQueryWithParams,
  buildTracesQueryWithParams,
  parseCustomColumnsJson,
} from "@/lib/actions/traces/utils";
import { clickhouseClient } from "@/lib/clickhouse/client.ts";
import { getTimeRange } from "@/lib/clickhouse/utils";
import { type TraceRow } from "@/lib/traces/types.ts";

import { DEFAULT_SEARCH_MAX_HITS } from "./utils";

export const GetTracesSchema = PaginationFiltersSchema.extend({
  ...TimeRangeSchema.shape,
  projectId: z.guid(),
  traceType: z
    .enum(["DEFAULT", "EVALUATION", "EVENT", "PLAYGROUND"])
    .nullable()
    .optional()
    .transform((val) => val || "DEFAULT"),
  search: z.string().nullable().optional(),
  searchMode: z.enum(["text", "ai"]).optional(),
  searchIn: z.array(z.string()).default([]),
  sortSql: z.string().optional(),
  customColumns: z.string().optional(),
});

export const DeleteTracesSchema = z.object({
  projectId: z.guid(),
  traceIds: z.array(z.string()).min(1),
});

export async function getTraces(input: z.infer<typeof GetTracesSchema>): Promise<{ items: TraceRow[] }> {
  const {
    projectId,
    pastHours,
    startDate: startTime,
    endDate: endTime,
    pageNumber,
    pageSize,
    traceType,
    search,
    searchMode,
    searchIn,
    filter: inputFilters,
    sortBy,
    sortSql,
    sortDirection,
    customColumns: customColumnsJson,
  } = input;

  const filters: Filter[] = compact(inputFilters);

  let limit = pageSize;
  let offset = Math.max(0, pageNumber * pageSize);

  const { traceIds, noMatches, spanHits, aiMatches } = await resolveTraceSearch({
    projectId,
    search,
    searchMode,
    searchIn,
    timeRange: getTimeRange(pastHours, startTime, endTime),
    getSnippets: true,
  });

  if (search) {
    if (noMatches) {
      return { items: [] };
    } else {
      // no pagination for search results, use default limit
      limit = DEFAULT_SEARCH_MAX_HITS;
      offset = 0;
    }
  }

  const customColumns = parseCustomColumnsJson(customColumnsJson);

  const { query: mainQuery, parameters: mainParams } = buildTracesQueryWithParams({
    projectId,
    traceType,
    traceIds,
    filters,
    limit,
    offset,
    startTime,
    endTime,
    pastHours,
    sortBy,
    sortSql,
    sortDirection: sortDirection as "ASC" | "DESC" | undefined,
    customColumns,
  });

  const items = await executeQuery<TraceRow>({ query: mainQuery, parameters: mainParams, projectId });

  // If we have traceIds from search, sort items to match the search order
  if (search && traceIds.length > 0) {
    const traceIdIndexMap = new Map(traceIds.map((id, index) => [id, index]));
    items.sort((a, b) => {
      const indexA = traceIdIndexMap.get(a.id) ?? Infinity;
      const indexB = traceIdIndexMap.get(b.id) ?? Infinity;
      return indexA - indexB;
    });

    const aiMatchMap = new Map(aiMatches.map((m) => [m.traceId, m]));
    const snippetMap = new Map<string, SpanSearchHit>();
    const snippetsCountMap = new Map<string, number>();
    for (const hit of spanHits) {
      snippetsCountMap.set(hit.trace_id, (snippetsCountMap.get(hit.trace_id) ?? 0) + 1);
      if (!snippetMap.has(hit.trace_id) && (hit.input_snippet || hit.output_snippet || hit.attributes_snippet)) {
        snippetMap.set(hit.trace_id, hit);
      }
    }
    for (const item of items) {
      const hit = snippetMap.get(item.id);
      if (hit) {
        item.inputSnippet = hit.input_snippet;
        item.outputSnippet = hit.output_snippet;
        item.attributesSnippet = hit.attributes_snippet;
      }
      item.snippetsCount = snippetsCountMap.get(item.id) ?? 0;
      const aiMatch = aiMatchMap.get(item.id);
      if (aiMatch) {
        item.aiMatch = { confidence: aiMatch.confidence, preview: aiMatch.preview ?? undefined };
      }
    }
  }

  return {
    items,
  };
}

export async function countTraces(input: z.infer<typeof GetTracesSchema>): Promise<{ count: number }> {
  const {
    projectId,
    pastHours,
    startDate: startTime,
    endDate: endTime,
    traceType,
    search,
    searchMode,
    searchIn,
    filter: inputFilters,
    customColumns: customColumnsJson,
  } = input;

  const filters: Filter[] = compact(inputFilters);

  const customColumns = parseCustomColumnsJson(customColumnsJson);

  const { traceIds, noMatches } = await resolveTraceSearch({
    projectId,
    search,
    searchMode,
    searchIn,
    timeRange: getTimeRange(pastHours, startTime, endTime),
  });

  if (noMatches) {
    return { count: 0 };
  }

  const { query: countQuery, parameters: countParams } = buildTracesCountQueryWithParams({
    projectId,
    traceType,
    traceIds,
    filters,
    startTime,
    endTime,
    pastHours,
    customColumns,
  });

  const result = await executeQuery<{ count: number }>({
    query: countQuery,
    parameters: countParams,
    projectId,
  });

  return {
    count: result[0]?.count ?? 0,
  };
}

export async function deleteTraces(input: z.infer<typeof DeleteTracesSchema>) {
  const { projectId, traceIds } = input;

  await clickhouseClient.command({
    query: `
        DELETE FROM spans
        WHERE project_id = {projectId: UUID} 
            AND trace_id in ({traceIds: Array(UUID)})
      `,
    query_params: {
      traceIds,
      projectId,
    },
  });
}

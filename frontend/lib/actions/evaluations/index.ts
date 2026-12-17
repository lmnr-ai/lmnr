import { and, desc, eq, getTableColumns, inArray, type SQL, sql } from "drizzle-orm";
import { compact } from "lodash";
import { z } from "zod/v4";

import { type Filter } from "@/lib/actions/common/filters";
import { parseJsonFilterValue } from "@/lib/actions/common/json-filter";
import { PaginationFiltersSchema } from "@/lib/actions/common/types";
import { tryParseJson } from "@/lib/actions/common/utils.ts";
import { executeQuery } from "@/lib/actions/sql";
import { clickhouseClient } from "@/lib/clickhouse/client";
import { db } from "@/lib/db/drizzle";
import { datasetsV2, evaluations } from "@/lib/db/migrations/schema";
import { filtersToSql } from "@/lib/db/modifiers";
import { paginatedGet } from "@/lib/db/utils";
import { type Evaluation } from "@/lib/evaluation/types";

export const GetEvaluationsSchema = PaginationFiltersSchema.extend({
  projectId: z.guid(),
  groupId: z.string().nullable().optional(),
  search: z.string().nullable().optional(),
});

export const DeleteEvaluationsSchema = z.object({
  projectId: z.guid(),
  evaluationIds: z.array(z.guid()),
});

/** Postgres twin of `chJsonKeyValueCondition`: same operators, same meaning. */
const metadataFilterSql = (operator: Filter["operator"], raw: Filter["value"]): SQL => {
  const parsed = parseJsonFilterValue(raw);
  if (!parsed) return sql`1=1`;
  const { key, value } = parsed;
  const item = sql`(${evaluations.metadata} -> ${key}::text)`;
  // COALESCE: a missing key or NULL metadata makes a match NULL, which must read as false.
  const equals = sql`COALESCE((${evaluations.metadata} @> ${JSON.stringify({ [key]: tryParseJson(value) })}::jsonb OR ${evaluations.metadata} ->> ${key}::text = ${value}), false)`;
  const isList = sql`COALESCE(jsonb_typeof(${item}) = 'array', false)`;
  const listHas = sql`COALESCE((${item} @> ${JSON.stringify([tryParseJson(value)])}::jsonb OR ${item} @> ${JSON.stringify([value])}::jsonb), false)`;

  switch (operator) {
    case "ne":
      return sql`(${item} IS NOT NULL AND NOT ${equals})`;
    case "includes":
      return sql`(${isList} AND ${listHas})`;
    case "not_includes":
      return sql`(${isList} AND NOT ${listHas})`;
    default:
      return equals;
  }
};

export async function getEvaluations(input: z.infer<typeof GetEvaluationsSchema>) {
  const { projectId, groupId, pageSize, pageNumber, search, filter } = input;

  const urlParamFilters: Filter[] = compact(filter);

  const baseFilters: SQL[] = [eq(evaluations.projectId, projectId)];
  if (groupId) {
    baseFilters.push(eq(evaluations.groupId, groupId));
  }

  const searchFilter = search && search.trim() !== "" ? sql`${evaluations.name} ILIKE ${`%${search.trim()}%`}` : null;

  const metadataFilters = urlParamFilters
    .filter((filter) => filter.column === "metadata")
    .map((filter) => metadataFilterSql(filter.operator, filter.value));

  const otherFilters = urlParamFilters.filter((filter) => filter.column !== "metadata");

  const dataPointsCountFilters = otherFilters.filter((f) => f.column === "dataPointsCount");

  // For filtering purposes, create an expression that checks against the count map
  // Since we can't use ClickHouse in Drizzle filters, we'll filter before paginating
  const sqlFilters = filtersToSql(
    otherFilters.filter((f) => f.column !== "dataPointsCount"),
    [],
    {}
  );

  const allFilters = [...baseFilters, ...(searchFilter ? [searchFilter] : []), ...metadataFilters, ...sqlFilters];

  // If dataPointsCount filters are present, we need to filter by evaluation IDs first
  let evaluationIdFilter: SQL | null = null;
  if (dataPointsCountFilters.length > 0) {
    // First, get all evaluation IDs that match the base filters (project, group, search, metadata)
    const allEvaluations = await db
      .select({ id: evaluations.id })
      .from(evaluations)
      .where(and(...allFilters));

    const allEvaluationIds = allEvaluations.map((e) => e.id);

    if (allEvaluationIds.length === 0) {
      // No evaluations exist with the base filters
      return {
        items: [],
        totalCount: 0,
      };
    }

    // Get counts from ClickHouse for these evaluations
    const datapointCounts = await executeQuery<{ evaluation_id: string; count: number }>({
      projectId,
      query: `
        SELECT 
          evaluation_id,
          COUNT(*) as count
        FROM evaluation_trials
        WHERE evaluation_id IN {evaluationIds:Array(String)}
        GROUP BY evaluation_id
      `,
      parameters: {
        projectId,
        evaluationIds: allEvaluationIds,
      },
    });

    // Create a count map, defaulting to 0 for evaluations not in ClickHouse results
    const countMap = new Map<string, number>();
    for (const evalId of allEvaluationIds) {
      countMap.set(evalId, 0); // Default to 0
    }
    for (const row of datapointCounts) {
      countMap.set(row.evaluation_id, row.count);
    }

    // Filter evaluation IDs based on dataPointsCount filters
    const matchingEvaluationIds = allEvaluationIds.filter((evalId) => {
      const count = countMap.get(evalId) || 0;
      return dataPointsCountFilters.every((filter) => {
        const value = Number(filter.value);
        switch (filter.operator) {
          case "eq":
            return count === value;
          case "ne":
            return count !== value;
          case "gt":
            return count > value;
          case "gte":
            return count >= value;
          case "lt":
            return count < value;
          case "lte":
            return count <= value;
          default:
            return true;
        }
      });
    });

    if (matchingEvaluationIds.length === 0) {
      // No evaluations match the filter, return empty result
      return {
        items: [],
        totalCount: 0,
      };
    }

    evaluationIdFilter = inArray(evaluations.id, matchingEvaluationIds);
  }

  const filtersWithEvaluationIds = evaluationIdFilter ? [...allFilters, evaluationIdFilter] : allFilters;

  const result = await paginatedGet<any, Evaluation>({
    table: evaluations,
    columns: getTableColumns(evaluations),
    filters: filtersWithEvaluationIds,
    pageSize,
    pageNumber,
    orderBy: [desc(evaluations.createdAt)],
  });

  // Fetch counts for the returned evaluations to include in the response
  let itemsWithCounts = result.items;
  if (result.items.length > 0) {
    const datapointCounts = await executeQuery<{ evaluation_id: string; count: number }>({
      projectId,
      query: `
        SELECT 
          evaluation_id,
          COUNT(*) as count
        FROM evaluation_trials
        WHERE evaluation_id IN {evaluationIds:Array(String)}
        GROUP BY evaluation_id
      `,
      parameters: {
        projectId,
        evaluationIds: result.items.map((e: Evaluation) => e.id),
      },
    });

    const countMap = new Map(datapointCounts.map((row) => [row.evaluation_id, row.count]));

    const datasetNames = [...new Set(result.items.map((e: Evaluation) => e.datasetV2Id).filter(Boolean))] as string[];
    const existingDatasets = datasetNames.length
      ? await db
          .select({ id: datasetsV2.id })
          .from(datasetsV2)
          .where(and(eq(datasetsV2.projectId, projectId), inArray(datasetsV2.id, datasetNames)))
      : [];
    const existing = new Set(existingDatasets.map((d) => d.id));

    itemsWithCounts = result.items.map((evaluation: Evaluation) => ({
      ...evaluation,
      dataPointsCount: countMap.get(evaluation.id) || 0,
      datasetExists: !!evaluation.datasetV2Id && existing.has(evaluation.datasetV2Id),
    }));
  }

  return {
    ...result,
    items: itemsWithCounts,
  };
}

export async function deleteEvaluations(input: z.infer<typeof DeleteEvaluationsSchema>) {
  const { projectId, evaluationIds } = DeleteEvaluationsSchema.parse(input);

  await db.delete(evaluations).where(and(inArray(evaluations.id, evaluationIds), eq(evaluations.projectId, projectId)));

  try {
    await clickhouseClient.command({
      query: `
        DELETE FROM evaluation_datapoints
        WHERE project_id = {projectId: UUID}
          AND evaluation_id IN ({evaluationIds: Array(UUID)})
      `,
      query_params: {
        projectId,
        evaluationIds,
      },
    });
  } catch (error) {
    console.error("Failed to delete evaluation datapoints from ClickHouse:", error);
  }
}

export async function getGroupEvaluationsInfo(projectId: string, groupId: string) {
  return db
    .select({ id: evaluations.id, name: evaluations.name, metadata: evaluations.metadata })
    .from(evaluations)
    .where(and(eq(evaluations.projectId, projectId), eq(evaluations.groupId, groupId)));
}

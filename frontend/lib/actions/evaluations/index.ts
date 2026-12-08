import { and, desc, eq, getTableColumns, gte, inArray, lt, type SQL, sql } from "drizzle-orm";
import { compact } from "lodash";
import { z } from "zod/v4";

import { type Filter } from "@/lib/actions/common/filters";
import { PaginationFiltersSchema } from "@/lib/actions/common/types";
import { tryParseJson } from "@/lib/actions/common/utils.ts";
import { executeQuery } from "@/lib/actions/sql";
import { clickhouseClient } from "@/lib/clickhouse/client";
import { db } from "@/lib/db/drizzle";
import { datasetsV2, evaluations } from "@/lib/db/migrations/schema";
import { filtersToSql } from "@/lib/db/modifiers";
import { paginatedGet } from "@/lib/db/utils";
import { compareDaysDesc, OLDER_SECTION } from "@/lib/evaluation/days";
import { type Evaluation, type EvaluationGroup } from "@/lib/evaluation/types";

export const GetEvaluationsSchema = PaginationFiltersSchema.extend({
  projectId: z.guid(),
  groupId: z.string().nullable().optional(),
  search: z.string().nullable().optional(),
  startTime: z.iso.datetime().nullable().optional(),
  endTime: z.iso.datetime().nullable().optional(),
});

const isValidTimeZone = (timeZone: string) => {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone });
    return true;
  } catch {
    return false;
  }
};

// IANA names only: Postgres reads offset-style strings (`+03:00`, `UTC+3`) as POSIX zones
// with the sign inverted, so they'd bucket days differently from the browser.
export const TimeZoneSchema = z
  .string()
  .max(64)
  .regex(/^[A-Za-z][A-Za-z0-9_+-]*(\/[A-Za-z0-9_+-]+)*$/)
  .refine(isValidTimeZone, "Unknown time zone");

export const GetEvaluationGroupsSchema = z.object({
  projectId: z.guid(),
  timeZone: TimeZoneSchema.default("UTC"),
  since: z.iso.date().optional(),
});

export const DeleteEvaluationsSchema = z.object({
  projectId: z.guid(),
  evaluationIds: z.array(z.guid()),
});

export async function getEvaluations(input: z.infer<typeof GetEvaluationsSchema>) {
  const { projectId, groupId, pageSize, pageNumber, search, filter, startTime, endTime } = input;

  const urlParamFilters: Filter[] = compact(filter);

  const baseFilters: SQL[] = [eq(evaluations.projectId, projectId)];
  if (groupId) {
    baseFilters.push(eq(evaluations.groupId, groupId));
  }
  if (startTime) {
    baseFilters.push(gte(evaluations.createdAt, startTime));
  }
  if (endTime) {
    baseFilters.push(lt(evaluations.createdAt, endTime));
  }

  const searchFilter = search && search.trim() !== "" ? sql`${evaluations.name} ILIKE ${`%${search.trim()}%`}` : null;

  const metadataFilters = urlParamFilters
    .filter((filter) => filter.column === "metadata" && filter.operator === "eq")
    .map((filter) => {
      const [key, value] = String(filter.value).split(/=(.*)/);
      if (key && value) {
        const parsedValue = tryParseJson(value);
        const typedMatch = sql`${evaluations.metadata} @> ${JSON.stringify({ [key]: parsedValue })}`;
        const stringMatch = sql`${evaluations.metadata}->>${key} = ${String(value)}`;
        return sql`(${typedMatch} OR ${stringMatch})`;
      }
      return sql`1=1`;
    });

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

export async function getGroupEvaluationsInfo(
  projectId: string,
  groupId: string,
  range?: { startTime?: string | null; endTime?: string | null }
) {
  return db
    .select({ id: evaluations.id, name: evaluations.name, metadata: evaluations.metadata })
    .from(evaluations)
    .where(
      and(
        eq(evaluations.projectId, projectId),
        eq(evaluations.groupId, groupId),
        range?.startTime ? gte(evaluations.createdAt, range.startTime) : undefined,
        range?.endTime ? lt(evaluations.createdAt, range.endTime) : undefined
      )
    );
}

/**
 * Every group in the project with its runs bucketed by calendar day in `timeZone`, days before
 * `since` merged into one `OLDER_SECTION` bucket. Latest group first, latest day first within each.
 */
export async function getEvaluationGroups(input: z.input<typeof GetEvaluationGroupsSchema>) {
  const { projectId, timeZone, since } = GetEvaluationGroupsSchema.parse(input);

  const localDay = sql<string>`to_char(${evaluations.createdAt} AT TIME ZONE ${timeZone}, 'YYYY-MM-DD')`;
  const day = since
    ? sql<string>`CASE WHEN ${localDay} >= ${since} THEN ${localDay} ELSE ${OLDER_SECTION} END`
    : localDay;
  const rows = await db
    .select({
      groupId: evaluations.groupId,
      day: day.as("day"),
      lastEvaluationCreatedAt: sql<string>`MAX(${evaluations.createdAt})`.as("lastEvaluationCreatedAt"),
      firstEvaluationCreatedAt: sql<string>`MIN(${evaluations.createdAt})`.as("firstEvaluationCreatedAt"),
      runCount: sql<number>`COUNT(*)::int`.as("runCount"),
    })
    .from(evaluations)
    .where(eq(evaluations.projectId, projectId))
    // By alias: the tz is a bound param, so repeating the expression would not match the SELECT's.
    .groupBy(evaluations.groupId, sql`"day"`);

  const toIso = (value: string | Date) => new Date(value).toISOString();
  const groups = new Map<string, EvaluationGroup>();
  for (const row of rows) {
    const last = toIso(row.lastEvaluationCreatedAt);
    const first = toIso(row.firstEvaluationCreatedAt);
    const group = groups.get(row.groupId);
    const dayBucket = { day: row.day, lastEvaluationCreatedAt: last, runCount: row.runCount };
    if (!group) {
      groups.set(row.groupId, {
        groupId: row.groupId,
        lastEvaluationCreatedAt: last,
        firstEvaluationCreatedAt: first,
        runCount: row.runCount,
        days: [dayBucket],
      });
      continue;
    }
    if (last > group.lastEvaluationCreatedAt) group.lastEvaluationCreatedAt = last;
    if (first < group.firstEvaluationCreatedAt) group.firstEvaluationCreatedAt = first;
    group.runCount += row.runCount;
    group.days.push(dayBucket);
  }

  return [...groups.values()]
    .map((g) => ({ ...g, days: g.days.sort((a, b) => compareDaysDesc(a.day, b.day)) }))
    .sort((a, b) => (a.lastEvaluationCreatedAt < b.lastEvaluationCreatedAt ? 1 : -1));
}

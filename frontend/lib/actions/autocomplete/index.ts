import { z } from "zod/v4";

import { getTopSuggestions, isAutocompleteCacheExists } from "@/lib/actions/autocomplete/cache.ts";
import { FIELD_TO_CACHE_KEY } from "@/lib/actions/autocomplete/fields";
import { executeQuery } from "@/lib/actions/sql";

const GetAutocompleteSuggestionsSchema = z.object({
  projectId: z.guid(),
  entity: z.enum(["traces", "spans", "sessions"]),
  field: z.string().optional(),
});

export type AutocompleteSuggestion = {
  field: string;
  value: string;
  /** Id of the entity behind the value, when the UI draws something from it (a cluster's color). */
  id?: string;
};

const getSuggestions = async (resource: string, projectId: string, field: string): Promise<string[]> => {
  const exists = await isAutocompleteCacheExists("spans", projectId, "names");

  if (exists) {
    return await getTopSuggestions(resource, projectId, field);
  }

  const { queries } = getAutocompleteQueries(field);
  const results = await Promise.all(queries.map((query) => executeQuery<{ value: string }>({ query, projectId })));

  return results.flatMap((result) => result.map((r) => r.value));
};

// Read live, not from the span-name cache: a project has at most a few thousand clusters, all in `clusters_dict`.
// A name shared across signals takes the id (and so the color) of its largest cluster.
const getClusterNameSuggestions = async (projectId: string): Promise<{ value: string; id: string }[]> =>
  executeQuery<{ value: string; id: string }>({
    projectId,
    query: `SELECT name AS value, argMax(id, num_signal_events) AS id FROM clusters WHERE name != ''
      GROUP BY name ORDER BY max(num_signal_events) DESC LIMIT 2000`,
  });

const getSpansSuggestions = async (projectId: string): Promise<AutocompleteSuggestion[]> => {
  const [names, tags, models] = await Promise.all([
    getSuggestions("spans", projectId, "names"),
    getSuggestions("spans", projectId, "tags"),
    getSuggestions("spans", projectId, "models"),
  ]);

  return [
    ...names.map((value) => ({ field: "name", value })),
    ...models.map((value) => ({ field: "model", value })),
    ...tags.map((value) => ({ field: "tags", value })),
  ];
};

const getTracesSuggestions = async (projectId: string): Promise<AutocompleteSuggestion[]> => {
  const [topSpanNames, spanNames, tags, clusters] = await Promise.all([
    getSuggestions("spans", projectId, "top_span_names"),
    getSuggestions("spans", projectId, "names"),
    getSuggestions("spans", projectId, "tags"),
    getClusterNameSuggestions(projectId),
  ]);

  return [
    ...topSpanNames.map((value) => ({ field: "top_span_name", value })),
    ...spanNames.map((value) => ({ field: "span_names", value })),
    ...tags.map((value) => ({ field: "tags", value })),
    ...clusters.map(({ value, id }) => ({ field: "clusters", value, id })),
  ];
};

const getFieldSuggestions = async (
  entity: "traces" | "spans" | "sessions",
  projectId: string,
  field: string
): Promise<AutocompleteSuggestion[]> => {
  if (entity !== "spans" && field === "clusters") {
    return (await getClusterNameSuggestions(projectId)).map(({ value, id }) => ({ field, value, id }));
  }

  const cacheKey = FIELD_TO_CACHE_KEY[entity]?.[field];
  if (!cacheKey) {
    return [];
  }

  const values = await getSuggestions("spans", projectId, cacheKey);
  return values.map((value) => ({ field, value }));
};

export async function getAutocompleteSuggestions(
  input: z.infer<typeof GetAutocompleteSuggestionsSchema>
): Promise<AutocompleteSuggestion[]> {
  const { projectId, entity, field } = GetAutocompleteSuggestionsSchema.parse(input);

  // If a specific field is requested, only fetch for that field
  if (field) {
    return await getFieldSuggestions(entity, projectId, field);
  }

  if (entity === "spans") {
    return await getSpansSuggestions(projectId);
  }
  if (entity === "sessions") {
    return (await getClusterNameSuggestions(projectId)).map(({ value, id }) => ({ field: "clusters", value, id }));
  }
  return await getTracesSuggestions(projectId);
}

const getAutocompleteQueries = (field: string): { queries: string[] } => {
  switch (field) {
    case "names":
      return {
        queries: [
          `SELECT arrayJoin(topK(512)(name)) as value FROM spans WHERE start_time >= now() - INTERVAL 7 days AND start_time < now() AND name != ''`,
        ],
      };
    case "top_span_names":
      return {
        queries: [
          `SELECT arrayJoin(topK(512)(name)) as value FROM spans WHERE start_time >= now() - INTERVAL 7 days AND start_time < now() AND parent_span_id = '00000000-0000-0000-0000-000000000000' AND name != ''`,
        ],
      };
    case "models":
      return {
        queries: [
          `SELECT arrayJoin(topK(256)(request_model)) as value FROM spans WHERE start_time >= now() - INTERVAL 7 days AND start_time < now() AND request_model != ''`,
          `SELECT arrayJoin(topK(256)(response_model)) as value FROM spans WHERE start_time >= now() - INTERVAL 7 days AND start_time < now() AND response_model != ''`,
        ],
      };
    case "tags":
      return {
        queries: [
          `SELECT arrayJoin(topK(512)(tag)) as value FROM spans ARRAY JOIN tags AS tag WHERE start_time >= now() - INTERVAL 7 days AND start_time < now() AND tag != ''`,
        ],
      };
    default:
      return { queries: [] };
  }
};

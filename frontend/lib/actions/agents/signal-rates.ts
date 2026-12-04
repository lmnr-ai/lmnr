import { and, eq, inArray, sql } from "drizzle-orm";
import { z } from "zod/v4";

import { type AgentSignalRates } from "@/lib/actions/agents";
import { shownVersionIds } from "@/lib/actions/agents/deleted-versions";
import { buildTimeRangeWithFill } from "@/lib/actions/common/query-builder";
import { TimeRangeSchema } from "@/lib/actions/common/types";
import { executeQuery } from "@/lib/actions/sql";
import { db } from "@/lib/db/drizzle";
import { agents, agentVersions, signals } from "@/lib/db/migrations/schema";

const DEFAULT_PAST_HOURS = "168";

/** Lowercased names of the signal the versions page shows, by preference. */
const SHOWN_SIGNAL_NAMES = ["issues", "failure detector"];

export const GetAgentSignalRatesSchema = TimeRangeSchema.extend({
  projectId: z.guid(),
  agentId: z.guid(),
});

interface VersionCountRow {
  versionHash: string;
  /** UInt64, quoted unless the server disables `output_format_json_quote_64bit_integers`. */
  traces: number | string;
}

/** Per version, how many of its traces the shown signal evaluated and how many it raised events on. */
export async function getAgentSignalRates(
  input: z.infer<typeof GetAgentSignalRatesSchema>
): Promise<AgentSignalRates | null> {
  const { projectId, agentId, startDate, endDate, ...range } = GetAgentSignalRatesSchema.parse(input);
  const pastHours = range.pastHours ?? (startDate ? undefined : DEFAULT_PAST_HOURS);

  const [agent] = await db
    .select({ agentHash: agents.agentHash })
    .from(agents)
    .where(and(eq(agents.id, agentId), eq(agents.projectId, projectId)))
    .limit(1);
  if (!agent) return null;

  const candidates = await db
    .select({ id: signals.id, name: signals.name })
    .from(signals)
    .where(and(eq(signals.projectId, projectId), inArray(sql`lower(${signals.name})`, SHOWN_SIGNAL_NAMES)));
  const signal = SHOWN_SIGNAL_NAMES.map((name) => candidates.find((s) => s.name.toLowerCase() === name)).find(
    (s) => s !== undefined
  );
  if (!signal) return { signal: null, items: [] };

  const versions = await db
    .select({
      id: agentVersions.id,
      versionHash: agentVersions.versionHash,
      versionNumber: agentVersions.versionNumber,
      deletedAt: agentVersions.deletedAt,
    })
    .from(agentVersions)
    .where(and(eq(agentVersions.agentId, agentId), eq(agentVersions.projectId, projectId)));
  const shownAs = shownVersionIds(versions);
  const idByHash = new Map(versions.map((v) => [v.versionHash, shownAs.get(v.id)]));

  const { condition: timeCondition, params: timeParams } = buildTimeRangeWithFill({
    startTime: startDate,
    endTime: endDate,
    pastHours,
  });
  const conditions = ["tupleElement(v, 'agent_hash') = {agentHash:String}", ...(timeCondition ? [timeCondition] : [])];

  // A trace carries one tuple per model, so it is grouped down to one version first.
  const versionTraces = `
    SELECT id, any(tupleElement(v, 'version_hash')) AS version_hash
    FROM traces
    ARRAY JOIN agent_versions AS v
    WHERE ${conditions.join(" AND ")}
    GROUP BY id
  `;
  const countTraces = (table: string, filter: string) => `
    SELECT t.version_hash AS versionHash, uniqExact(s.trace_id) AS traces
    FROM ${table} AS s
    INNER JOIN (${versionTraces}) AS t ON t.id = s.trace_id
    WHERE s.signal_id = {signalId:UUID} ${filter}
    GROUP BY versionHash
  `;

  const parameters = { ...timeParams, agentHash: agent.agentHash, signalId: signal.id };
  const [evaluated, flagged] = await Promise.all([
    executeQuery<VersionCountRow>({
      query: countTraces("signal_runs", "AND s.status = 'COMPLETED'"),
      parameters,
      projectId,
    }),
    executeQuery<VersionCountRow>({ query: countTraces("signal_events", ""), parameters, projectId }),
  ]);

  const byVersion = new Map<string, { traces: number; events: number }>();
  const add = (rows: VersionCountRow[], key: "traces" | "events") => {
    for (const row of rows) {
      const versionId = idByHash.get(row.versionHash);
      if (!versionId) continue;
      const counts = byVersion.get(versionId) ?? { traces: 0, events: 0 };
      counts[key] += Number(row.traces);
      byVersion.set(versionId, counts);
    }
  };
  add(evaluated, "traces");
  add(flagged, "events");

  return {
    signal,
    items: [...byVersion].filter(([, c]) => c.traces > 0).map(([versionId, c]) => ({ versionId, ...c })),
  };
}

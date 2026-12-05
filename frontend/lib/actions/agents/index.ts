import { and, asc, count, desc, eq, inArray, isNull } from "drizzle-orm";
import { z } from "zod/v4";

import { db } from "@/lib/db/drizzle";
import { agentReleases, agents, agentVersionModels, agentVersions } from "@/lib/db/migrations/schema";

import { type AgentDefinition, AgentDefinitionSchema } from "./definition";
import { shownVersionIds } from "./deleted-versions";

export type { AgentDefinition } from "./definition";

const VERSIONS_LIMIT = 50;

export const GetAgentsSchema = z.object({
  projectId: z.guid(),
});

export interface AgentListItem {
  id: string;
  /** `null` until generated or set by a user. */
  name: string | null;
  agentHash: string;
  createdAt: string;
  versionCount: number;
}

/** Includes agents with no versions yet; their first version waits for a stable stretch. */
export async function getAgents(input: z.infer<typeof GetAgentsSchema>): Promise<AgentListItem[]> {
  const { projectId } = GetAgentsSchema.parse(input);

  return db
    .select({
      id: agents.id,
      name: agents.name,
      agentHash: agents.agentHash,
      createdAt: agents.createdAt,
      versionCount: count(agentVersions.id),
    })
    .from(agents)
    .leftJoin(agentVersions, and(eq(agentVersions.agentId, agents.id), isNull(agentVersions.deletedAt)))
    .where(eq(agents.projectId, projectId))
    .groupBy(agents.id)
    .orderBy(desc(count(agentVersions.id)), desc(agents.createdAt))
    .limit(100);
}

export const GetAgentVersionsSchema = z.object({
  projectId: z.guid(),
  agentId: z.guid(),
});

const AgentVersionSourceSchema = z.object({
  status: z.enum(["verified", "unverified"]),
  summary: z.string(),
  /** Oldest first. */
  changes: z.array(
    z.object({ title: z.string(), url: z.string().startsWith("https://"), number: z.number().nullable() })
  ),
});

/** Where a release-mode version's change came from, as judged against the GitHub code changes. */
export type AgentVersionSource = z.infer<typeof AgentVersionSourceSchema>;

export interface AgentVersionItem {
  id: string;
  versionHash: string;
  versionNumber: number;
  /** The system prompt's lines shared by every trace of the version. */
  systemPrompt: string;
  /** The same for the tools, as app-server `tool_text::render` writes them; empty without tools. */
  toolDefinitions: string;
  /** Models seen running this version, oldest first. */
  models: string[];
  /** SDK releases (git SHAs) grouped into this version, newest first; empty for inferred versions. */
  releases: string[];
  /** `null` when it wasn't checked: inferred versions, or no connected repo has the release. */
  source: AgentVersionSource | null;
  createdAt: string;
}

export interface AgentVersionTracesPoint {
  timestamp: string;
  /** Trace count per version id, plus `UNVERSIONED_KEY` from `./types`. */
  [versionId: string]: number | string;
}

export interface AgentVersionSignalRate {
  versionId: string;
  /** Traces the signal finished evaluating. */
  traces: number;
  /** Of those, traces with at least one event. */
  events: number;
}

export interface AgentSignalRates {
  /** `null` when the project has none of the signals the page shows. */
  signal: { id: string; name: string } | null;
  items: AgentVersionSignalRate[];
}

/** The repo with an agent's latest release commit, from the GitHub integration (absent in OSS). */
export type AgentGithubRepo =
  | { status: "not_connected" }
  | { status: "no_release" }
  | { status: "not_found" }
  | { status: "linked"; repo: string };

export interface AgentVersionsResult {
  agent: {
    id: string;
    name: string | null;
    agentHash: string;
    createdAt: string;
    /** `null` for agents identified by the system prompt's first sentence. */
    definition: AgentDefinition | null;
    /** Versioned by SDK releases; set once most recent traces carry `LMNR_RELEASE`. */
    releaseMode: boolean;
  };
  versions: AgentVersionItem[];
}

export async function getAgentVersions(
  input: z.infer<typeof GetAgentVersionsSchema>
): Promise<AgentVersionsResult | null> {
  const { projectId, agentId } = GetAgentVersionsSchema.parse(input);

  const [row] = await db
    .select({
      id: agents.id,
      name: agents.name,
      agentHash: agents.agentHash,
      createdAt: agents.createdAt,
      definition: agents.definition,
      releaseMode: agents.releaseMode,
    })
    .from(agents)
    .where(and(eq(agents.id, agentId), eq(agents.projectId, projectId)))
    .limit(1);

  if (!row) return null;

  const agent = { ...row, definition: AgentDefinitionSchema.safeParse(row.definition).data ?? null };

  const versionRefs = await db
    .select({ id: agentVersions.id, versionNumber: agentVersions.versionNumber, deletedAt: agentVersions.deletedAt })
    .from(agentVersions)
    .where(and(eq(agentVersions.agentId, agentId), eq(agentVersions.projectId, projectId)));
  const shownAs = shownVersionIds(versionRefs);

  const versions = await db
    .select({
      id: agentVersions.id,
      versionHash: agentVersions.versionHash,
      versionNumber: agentVersions.versionNumber,
      systemPrompt: agentVersions.systemPrompt,
      toolDefinitions: agentVersions.toolDefinitions,
      source: agentVersions.source,
      createdAt: agentVersions.createdAt,
    })
    .from(agentVersions)
    .where(
      and(eq(agentVersions.agentId, agentId), eq(agentVersions.projectId, projectId), isNull(agentVersions.deletedAt))
    )
    .orderBy(desc(agentVersions.versionNumber))
    .limit(VERSIONS_LIMIT);

  if (versions.length === 0) return { agent, versions: [] };

  // The listed versions and the deleted ones shown as them.
  const listed = new Set(versions.map((v) => v.id));
  const versionIds = versionRefs.filter((v) => listed.has(shownAs.get(v.id) ?? "")).map((v) => v.id);
  const [models, releases] = await Promise.all([
    getVersionModels(projectId, versionIds, shownAs),
    getVersionReleases(projectId, versionIds, shownAs),
  ]);

  return {
    agent,
    versions: versions.map((version) => ({
      ...version,
      source: AgentVersionSourceSchema.safeParse(version.source).data ?? null,
      models: models.get(version.id) ?? [],
      releases: releases.get(version.id) ?? [],
    })),
  };
}

async function getVersionModels(
  projectId: string,
  versionIds: string[],
  shownAs: Map<string, string>
): Promise<Map<string, string[]>> {
  const rows = await db
    .select({ agentVersionId: agentVersionModels.agentVersionId, model: agentVersionModels.model })
    .from(agentVersionModels)
    .where(and(eq(agentVersionModels.projectId, projectId), inArray(agentVersionModels.agentVersionId, versionIds)))
    .orderBy(asc(agentVersionModels.createdAt));

  const models = new Map<string, string[]>();
  for (const row of rows) {
    const id = shownAs.get(row.agentVersionId) ?? row.agentVersionId;
    const seen = models.get(id) ?? [];
    if (!seen.includes(row.model)) models.set(id, [...seen, row.model]);
  }
  return models;
}

async function getVersionReleases(
  projectId: string,
  versionIds: string[],
  shownAs: Map<string, string>
): Promise<Map<string, string[]>> {
  const rows = await db
    .select({ versionId: agentReleases.versionId, release: agentReleases.release })
    .from(agentReleases)
    .where(and(eq(agentReleases.projectId, projectId), inArray(agentReleases.versionId, versionIds)))
    .orderBy(desc(agentReleases.firstSeen));

  const releases = new Map<string, string[]>();
  for (const row of rows) {
    if (!row.versionId) continue;
    const id = shownAs.get(row.versionId) ?? row.versionId;
    releases.set(id, [...(releases.get(id) ?? []), row.release]);
  }
  return releases;
}

export const RenameAgentSchema = z.object({
  projectId: z.guid(),
  agentId: z.guid(),
  name: z.string().trim().min(1, "Name is required").max(100),
});

export async function renameAgent(
  input: z.infer<typeof RenameAgentSchema>
): Promise<{ id: string; name: string | null } | null> {
  const { projectId, agentId, name } = RenameAgentSchema.parse(input);

  const [agent] = await db
    .update(agents)
    .set({ name })
    .where(and(eq(agents.id, agentId), eq(agents.projectId, projectId)))
    .returning({ id: agents.id, name: agents.name });

  return agent ?? null;
}

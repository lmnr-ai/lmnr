import * as Sentry from "@sentry/nextjs";
import { asc, count, eq, inArray, sql } from "drizzle-orm";
import { z } from "zod/v4";

import { checkUserWorkspaceRole } from "@/lib/actions/workspace/utils";
import { db } from "@/lib/db/drizzle";
import { llmFeatureRoutes, llmProfileModels, llmProfiles, projects, signals } from "@/lib/db/migrations/schema";
import { type WorkspaceRole } from "@/lib/workspaces/types";

import { callLlmProfiles } from "./app-server";
import {
  type ListedLlmProfile,
  LLM_PROFILE_PROVIDERS,
  type LlmModelUsage,
  type LlmProfile,
  type LlmProfileConfig,
  LlmProfileConfigSchema,
  secretsPresence,
} from "./schema";
import { decryptSecrets } from "./secrets";

/** Any workspace member may read and write profiles; there is no role gate. */
const MEMBER_ROLES: WorkspaceRole[] = ["member", "admin", "owner"];

const ListLlmProfilesSchema = z.object({ workspaceId: z.guid() });

// Shape only; the app-server validates contents and returns 400 with the message.
const DraftSchema = z.object({
  name: z.string().optional(),
  profile: z.object({ provider: z.enum(LLM_PROFILE_PROVIDERS), config: z.record(z.string(), z.unknown()) }).optional(),
  secrets: z.record(z.string(), z.unknown()).optional(),
  models: z.array(z.string()).optional(),
});

const CreateLlmProfileSchema = DraftSchema.extend({ workspaceId: z.guid() });

const UpdateLlmProfileSchema = DraftSchema.extend({ workspaceId: z.guid(), profileId: z.guid() });

const DeleteLlmProfileSchema = z.object({ workspaceId: z.guid(), profileId: z.guid() });

const ListProjectLlmProfilesSchema = z.object({ projectId: z.guid() });

export type CreateLlmProfileInput = z.infer<typeof CreateLlmProfileSchema>;
export type UpdateLlmProfileInput = z.infer<typeof UpdateLlmProfileSchema>;

type ProfileRow = typeof llmProfiles.$inferSelect;

async function toLlmProfile(row: ProfileRow, models: string[]): Promise<LlmProfile> {
  const parsed = LlmProfileConfigSchema.parse({ provider: row.provider, config: row.config });
  const decrypted = await decryptSecrets(row.id, row.secrets);
  return {
    ...parsed,
    id: row.id,
    workspaceId: row.workspaceId,
    name: row.name,
    models,
    secrets: secretsPresence(decrypted),
    createdAt: row.createdAt,
    updatedAt: row.updatedAt,
  };
}

/**
 * Rows edited in Postgres (e.g. `flow` profiles) can be unreadable here: secrets
 * copied from another row don't decrypt, since the profile id is their AAD. Such
 * a row is reported and left out rather than failing the whole list.
 */
async function toListedLlmProfile(row: ProfileRow, models: string[]): Promise<LlmProfile | null> {
  try {
    return await toLlmProfile(row, models);
  } catch (error) {
    Sentry.captureException(error, { tags: { source: "listLlmProfiles" }, extra: { profileId: row.id } });
    return null;
  }
}

async function loadModels(profileIds: string[]): Promise<Map<string, string[]>> {
  const models = new Map<string, string[]>();
  if (profileIds.length === 0) return models;
  const rows = await db
    .select({ profileId: llmProfileModels.profileId, name: llmProfileModels.name })
    .from(llmProfileModels)
    .where(inArray(llmProfileModels.profileId, profileIds))
    .orderBy(asc(llmProfileModels.createdAt), asc(llmProfileModels.name));
  for (const row of rows) {
    models.set(row.profileId, [...(models.get(row.profileId) ?? []), row.name]);
  }
  return models;
}

/**
 * Signals and feature routes per profile model, so the editor can block removing a pinned
 * model before save. Counts every referencing row, as the RESTRICT FKs do.
 */
async function loadModelUsage(profileIds: string[]): Promise<Map<string, Record<string, LlmModelUsage>>> {
  const usage = new Map<string, Record<string, LlmModelUsage>>();
  if (profileIds.length === 0) return usage;
  const [signalRows, routeRows] = await Promise.all([
    db
      .select({ profileId: signals.llmProfileId, model: signals.llmModel, count: count() })
      .from(signals)
      .where(inArray(signals.llmProfileId, profileIds))
      .groupBy(signals.llmProfileId, signals.llmModel),
    db
      .select({ profileId: llmFeatureRoutes.llmProfileId, model: llmFeatureRoutes.modelName, count: count() })
      .from(llmFeatureRoutes)
      .where(inArray(llmFeatureRoutes.llmProfileId, profileIds))
      .groupBy(llmFeatureRoutes.llmProfileId, llmFeatureRoutes.modelName),
  ]);
  const entry = (profileId: string, model: string): LlmModelUsage => {
    // Null prototype: model names are user input, and "__proto__" must stay a plain key.
    const models: Record<string, LlmModelUsage> = usage.get(profileId) ?? Object.create(null);
    usage.set(profileId, models);
    return (models[model] ??= { signals: 0, featureRoutes: 0 });
  };
  for (const row of signalRows) {
    if (row.profileId && row.model) entry(row.profileId, row.model).signals = row.count;
  }
  for (const row of routeRows) {
    entry(row.profileId, row.model).featureRoutes = row.count;
  }
  return usage;
}

export async function listLlmProfiles(input: z.infer<typeof ListLlmProfilesSchema>): Promise<ListedLlmProfile[]> {
  const { workspaceId } = ListLlmProfilesSchema.parse(input);
  await checkUserWorkspaceRole({ workspaceId, roles: MEMBER_ROLES });

  const rows = await db
    .select()
    .from(llmProfiles)
    .where(eq(llmProfiles.workspaceId, workspaceId))
    .orderBy(sql`lower(${llmProfiles.name})`, llmProfiles.name);

  const ids = rows.map((r) => r.id);
  const [models, usage] = await Promise.all([loadModels(ids), loadModelUsage(ids)]);
  const profiles = await Promise.all(rows.map((row) => toListedLlmProfile(row, models.get(row.id) ?? [])));
  return profiles
    .filter((profile) => profile !== null)
    .map((profile) => ({ ...profile, modelUsage: usage.get(profile.id) ?? {} }));
}

export type LlmProfileOption = {
  id: string;
  name: string;
  provider: LlmProfileConfig["provider"];
  models: string[];
};

/** The picker payload for the signal form: no config, no secrets, no role check beyond project access. */
export async function listProjectLlmProfileOptions(
  input: z.infer<typeof ListProjectLlmProfilesSchema>
): Promise<LlmProfileOption[]> {
  const { projectId } = ListProjectLlmProfilesSchema.parse(input);

  const rows = await db
    .select({ id: llmProfiles.id, name: llmProfiles.name, provider: llmProfiles.provider })
    .from(llmProfiles)
    .innerJoin(projects, eq(projects.workspaceId, llmProfiles.workspaceId))
    .where(eq(projects.id, projectId))
    .orderBy(sql`lower(${llmProfiles.name})`, llmProfiles.name);

  const models = await loadModels(rows.map((r) => r.id));
  return rows.map((row) => ({
    id: row.id,
    name: row.name,
    provider: row.provider as LlmProfileConfig["provider"],
    models: models.get(row.id) ?? [],
  }));
}

/** Flattens the form's `{ profile: { provider, config } }` into the app-server's body. */
function toAppServerBody({ name, profile, secrets, models }: z.infer<typeof DraftSchema>) {
  return { name, provider: profile?.provider, config: profile?.config, secrets, models };
}

// Writes live in the app-server (`llm/profiles/service/`): validation,
// secret merge/prune, encryption and cache invalidation happen there so the
// frontend, project-API and CLI surfaces cannot drift.

export async function createLlmProfile(input: CreateLlmProfileInput): Promise<LlmProfile> {
  const { workspaceId, ...draft } = CreateLlmProfileSchema.parse(input);
  await checkUserWorkspaceRole({ workspaceId, roles: MEMBER_ROLES });
  return callLlmProfiles<LlmProfile>(`/workspaces/${workspaceId}/llm-profiles`, {
    method: "POST",
    body: toAppServerBody(draft),
  });
}

export async function updateLlmProfile(input: UpdateLlmProfileInput): Promise<LlmProfile> {
  const { workspaceId, profileId, ...draft } = UpdateLlmProfileSchema.parse(input);
  await checkUserWorkspaceRole({ workspaceId, roles: MEMBER_ROLES });
  return callLlmProfiles<LlmProfile>(`/workspaces/${workspaceId}/llm-profiles/${profileId}`, {
    method: "PATCH",
    body: toAppServerBody(draft),
  });
}

export async function deleteLlmProfile(input: z.infer<typeof DeleteLlmProfileSchema>): Promise<LlmProfile> {
  const { workspaceId, profileId } = DeleteLlmProfileSchema.parse(input);
  await checkUserWorkspaceRole({ workspaceId, roles: MEMBER_ROLES });
  return callLlmProfiles<LlmProfile>(`/workspaces/${workspaceId}/llm-profiles/${profileId}`, { method: "DELETE" });
}

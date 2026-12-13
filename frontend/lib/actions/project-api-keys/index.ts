import { and, desc, eq, isNull, notLike, or, sql } from "drizzle-orm";
import { z } from "zod/v4";

import { checkUserWorkspaceRole } from "@/lib/actions/workspace/utils";
import { createProjectApiKey } from "@/lib/api-keys";
import { type WorkspaceUserApiKey } from "@/lib/api-keys/types";
import { cache, PROJECT_API_KEY_CACHE_KEY } from "@/lib/cache";
import { db } from "@/lib/db/drizzle";
import { projectApiKeys, projects } from "@/lib/db/migrations/schema";

// Keys Laminar mints for its own use, hidden from the API keys page: hosted eval run keys
// (`lmnr-internal-evals-`, `RUN_KEY_NAME_PREFIX` in app-server/src/hosted_evals/mod.rs) and agent sandbox keys.
export const INTERNAL_KEY_PREFIX = "lmnr-internal-";

const PROJECT_API_KEY_PREWARM_TTL_SECONDS = 7 * 24 * 60 * 60;

const CreateProjectApiKeySchema = z.object({
  projectId: z.guid(),
  name: z.string().optional().nullable(),
  isIngestOnly: z.boolean(),
  // User that created the key — recorded for UI/auditing only, never cached.
  userId: z.guid().optional().nullable(),
  // Absolute expiry as an ISO timestamp; null = never expires.
  expiresAt: z.string().optional().nullable(),
});

const GetProjectApiKeysSchema = z.object({
  projectId: z.guid(),
});

const GetUserApiKeysInWorkspaceSchema = z.object({
  workspaceId: z.guid(),
  userId: z.guid(),
});

const DeleteProjectApiKeySchema = z.object({
  projectId: z.guid(),
  id: z.guid(),
});

export interface ProjectApiKeyResponse {
  id: string;
  value: string;
  projectId: string;
  name: string | null;
  shorthand: string;
  isIngestOnly: boolean;
  expiresAt: string | null;
}

export async function createApiKey(input: z.infer<typeof CreateProjectApiKeySchema>): Promise<ProjectApiKeyResponse> {
  const { projectId, name, isIngestOnly, userId, expiresAt } = CreateProjectApiKeySchema.parse(input);

  const { value, hash, shorthand } = createProjectApiKey();

  const [key] = await db
    .insert(projectApiKeys)
    .values({
      projectId,
      name: name || null,
      hash,
      shorthand,
      isIngestOnly: isIngestOnly ?? false,
      userId: userId || null,
      expiresAt: expiresAt || null,
    })
    .returning();

  // Mirrors app-server's `ProjectApiKey`: expires_at for lazy expiry, id and
  // userId for audit attribution (an entry without id is re-read from the DB).
  const cacheKey = `${PROJECT_API_KEY_CACHE_KEY}:${hash}`;
  await cache.set(
    cacheKey,
    {
      id: key.id,
      userId: key.userId,
      projectId: key.projectId,
      name: key.name,
      hash: key.hash,
      shorthand: key.shorthand,
      isIngestOnly: key.isIngestOnly,
      expiresAt: key.expiresAt,
    },
    // Pre-warm only; app-server re-reads on a miss and checks expiresAt on every call.
    // The TTL bounds how long a key deleted outside deleteApiKey keeps authenticating.
    { expireAfterSeconds: PROJECT_API_KEY_PREWARM_TTL_SECONDS }
  );

  return {
    id: key.id,
    value,
    projectId,
    name: name || null,
    shorthand,
    isIngestOnly,
    expiresAt: key.expiresAt,
  };
}

export async function getApiKeys(input: z.infer<typeof GetProjectApiKeysSchema>): Promise<
  Array<{
    id: string;
    projectId: string;
    name?: string;
    shorthand: string;
    isIngestOnly: boolean;
    expiresAt: string | null;
  }>
> {
  const { projectId } = GetProjectApiKeysSchema.parse(input);

  const apiKeys = await db
    .select({
      id: projectApiKeys.id,
      projectId: projectApiKeys.projectId,
      name: projectApiKeys.name,
      shorthand: projectApiKeys.shorthand,
      isIngestOnly: projectApiKeys.isIngestOnly,
      expiresAt: projectApiKeys.expiresAt,
    })
    .from(projectApiKeys)
    .where(
      and(
        eq(projectApiKeys.projectId, projectId),
        or(isNull(projectApiKeys.name), notLike(projectApiKeys.name, `${INTERNAL_KEY_PREFIX}%`))
      )
    );

  // Convert null to undefined to match the expected type
  return apiKeys.map((key) => ({
    ...key,
    name: key.name ?? undefined,
    shorthand: key.shorthand ?? "",
  }));
}

// Keys a (possibly already removed) member created in any of the workspace's projects,
// so an admin can revoke them after the removal.
export async function getUserApiKeysInWorkspace(
  input: z.infer<typeof GetUserApiKeysInWorkspaceSchema>
): Promise<WorkspaceUserApiKey[]> {
  const { workspaceId, userId } = GetUserApiKeysInWorkspaceSchema.parse(input);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  const keys = await db
    .select({
      id: projectApiKeys.id,
      projectId: projectApiKeys.projectId,
      projectName: projects.name,
      name: projectApiKeys.name,
      shorthand: projectApiKeys.shorthand,
      isIngestOnly: projectApiKeys.isIngestOnly,
      expiresAt: projectApiKeys.expiresAt,
      createdAt: projectApiKeys.createdAt,
      lastUsedAt: projectApiKeys.lastUsedAt,
    })
    .from(projectApiKeys)
    .innerJoin(projects, eq(projectApiKeys.projectId, projects.id))
    .where(
      and(
        eq(projects.workspaceId, workspaceId),
        eq(projectApiKeys.userId, userId),
        or(isNull(projectApiKeys.name), notLike(projectApiKeys.name, `${INTERNAL_KEY_PREFIX}%`))
      )
    )
    .orderBy(sql`${projectApiKeys.lastUsedAt} desc nulls last`, desc(projectApiKeys.createdAt));

  return keys.map((key) => ({ ...key, name: key.name ?? undefined }));
}

export async function deleteApiKey(
  input: z.infer<typeof DeleteProjectApiKeySchema>
): Promise<{ name: string | null; shorthand: string } | undefined> {
  const { projectId, id } = DeleteProjectApiKeySchema.parse(input);

  // Delete from database and get the hash to clear from cache
  const deleted = await db
    .delete(projectApiKeys)
    .where(and(eq(projectApiKeys.id, id), eq(projectApiKeys.projectId, projectId)))
    .returning({ hash: projectApiKeys.hash, name: projectApiKeys.name, shorthand: projectApiKeys.shorthand });

  // Clear from cache if deleted
  if (deleted.length > 0) {
    const cacheKey = `${PROJECT_API_KEY_CACHE_KEY}:${deleted[0].hash}`;
    await cache.remove(cacheKey);
  }

  return deleted[0];
}

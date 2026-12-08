/**
 * Typed view of `projects.settings` JSONB. New settings = add a key here +
 * mirror in the Rust `ProjectSettings` struct (`app-server/src/db/projects.rs`).
 *
 * - Writes go through `updateProjectSettings` (this file). It validates the
 *   partial input via Zod, applies tier gates per key, merges with the
 *   existing JSONB via Postgres `||`, and invalidates the app-server's
 *   `project:{id}` cache so the next ingest batch sees the new value.
 * - The Rust app-server is read-only; it deserializes via serde_json with
 *   `#[serde(default)]` on every field so older rows / unknown keys don't
 *   break.
 */
import { eq, sql } from "drizzle-orm";
import { z } from "zod/v4";

import { ApiError } from "@/lib/api/errors";
import { cache, PROJECT_CACHE_KEY } from "@/lib/cache";
import { db } from "@/lib/db/drizzle";
import { projects, subscriptionTiers, workspaces } from "@/lib/db/migrations/schema";
import { Feature, isFeatureEnabled } from "@/lib/features/features";

import { DEFAULT_TRACE_END_TRIGGER, PII_MODES } from "./types";

const ProjectSettingsSchema = z
  .object({
    /// PII handling for span input/output. Pro-tier gated server-side. Only
    /// workspace owners/admins may change it (enforced in the settings route).
    piiMode: z.enum(PII_MODES),
    /// Per-project manual overrides of eval-score direction (score name ->
    /// isHigherBetter). Layered over the app-wide LLM-inferred defaults.
    /// Frontend-only; the Rust app-server ignores this key. Write the FULL
    /// map (JSONB `||` shallow-merges top-level keys, so a partial map would
    /// drop the other overrides).
    scoreDirectionOverrides: z.record(z.string(), z.boolean()),
    /// Trace health check slugs (`lib/trace-health/checks.ts`) hidden for every
    /// member of the project. Frontend-only. Plain strings rather than an enum
    /// of current slugs: a slug stored before its check was removed would fail
    /// the parse and reset every other setting to its default. Write the FULL
    /// list, for the same `||` reason as `scoreDirectionOverrides`.
    hiddenTraceHealthChecks: z.array(z.string().max(64)).max(100),
    /// When a trace counts as finished and is embedded for AI search. Read by
    /// the app-server; the "spans after trace end" health check reads it too.
    traceEndTrigger: z.discriminatedUnion("type", [
      z.object({ type: z.literal("rootSpanFinished") }),
      z.object({
        type: z.literal("spanName"),
        spanNames: z.array(z.string().trim().min(1).max(256)).min(1).max(20),
      }),
    ]),
  })
  // `.strict()` rejects unknown keys — a typo in the UI surfaces as 400
  // rather than silently dropping into the JSONB row.
  .strict();

export type ProjectSettings = z.infer<typeof ProjectSettingsSchema>;

/// Defaults applied when the row's JSONB is missing a key. Mirror of the
/// Rust `Default for ProjectSettings`.
const DEFAULT_PROJECT_SETTINGS: ProjectSettings = {
  piiMode: "off",
  scoreDirectionOverrides: {},
  hiddenTraceHealthChecks: [],
  traceEndTrigger: DEFAULT_TRACE_END_TRIGGER,
};

/**
 * Stored JSONB → typed settings. Unknown or malformed keys fall back to
 * defaults. The pre-`piiMode` `removePii` toggle is not migrated: `true`
 * reads as `redact` when `piiMode` is absent (the Rust reader applies the
 * same fallback), and `updateProjectSettings` keeps it mirrored for
 * app-server pods on the previous binary, which read only that boolean.
 */
export function parseStoredProjectSettings(raw: unknown): ProjectSettings {
  const { removePii, ...rest } = (raw ?? {}) as Record<string, unknown>;
  if (rest.piiMode === undefined && removePii === true) {
    rest.piiMode = "redact";
  }
  const parsed = ProjectSettingsSchema.partial().safeParse(rest);
  return { ...DEFAULT_PROJECT_SETTINGS, ...(parsed.success ? parsed.data : {}) };
}

export const UpdateProjectSettingsSchema = z.object({
  projectId: z.guid(),
  // `Partial` so callers can update one key without re-sending all of them.
  settings: ProjectSettingsSchema.partial(),
});

/// Per-key tier gate: a present key requires the Pro tier whenever the
/// predicate says the value turns the feature on. Keys absent here are
/// allowed on every tier.
const PRO_TIER_GATES: Partial<{ [K in keyof ProjectSettings]: (value: ProjectSettings[K]) => boolean }> = {
  piiMode: (mode) => mode !== "off",
};

const PRO_LIKE_TIERS = new Set(["pro", "enterprise"]);

export async function updateProjectSettings(input: z.infer<typeof UpdateProjectSettingsSchema>) {
  const { projectId, settings } = UpdateProjectSettingsSchema.parse(input);

  if (Object.keys(settings).length === 0) {
    return { success: true };
  }

  // Pro-tier gate: keep server-side. UI greys the same controls but a
  // forged request must still be rejected. We only run the lookup if the
  // request actually touches a gated key. Self-hosted installs aren't on the
  // tiered billing plan (their only seeded tier is "unlimited"), so the Pro
  // gate doesn't apply there — skip it entirely off Laminar Cloud.
  const enablesGatedKey =
    isFeatureEnabled(Feature.LAMINAR_CLOUD) &&
    (Object.keys(settings) as (keyof ProjectSettings)[]).some((k) => {
      const gate = PRO_TIER_GATES[k] as ((value: unknown) => boolean) | undefined;
      return gate !== undefined && settings[k] !== undefined && gate(settings[k]);
    });
  if (enablesGatedKey) {
    const rows = await db
      .select({ tierName: subscriptionTiers.name })
      .from(projects)
      .innerJoin(workspaces, eq(projects.workspaceId, workspaces.id))
      .innerJoin(subscriptionTiers, eq(workspaces.tierId, subscriptionTiers.id))
      .where(eq(projects.id, projectId))
      .limit(1);
    if (rows.length === 0) {
      throw new Error("Project not found");
    }
    const tierName = rows[0].tierName?.toLowerCase().trim();
    if (!tierName || !PRO_LIKE_TIERS.has(tierName)) {
      throw new ApiError("This setting requires the Scale plan", 403);
    }
  }

  // Mirror `piiMode` into the legacy `removePii` so an app-server pod still on
  // the previous binary, which reads only that boolean, follows the change.
  const stored = settings.piiMode === undefined ? settings : { ...settings, removePii: settings.piiMode !== "off" };

  // JSONB `||` is the natural partial-update primitive — top-level keys in
  // the incoming object overwrite their counterparts in the stored object,
  // unspecified keys are left alone. No read-modify-write race.
  const result = await db
    .update(projects)
    .set({ settings: sql`${projects.settings} || ${JSON.stringify(stored)}::jsonb` })
    .where(eq(projects.id, projectId));
  if (result.count === 0) {
    throw new Error("Project not found");
  }

  // App-server caches `ProjectWithWorkspaceBillingInfo` per project id; the
  // settings row lives on that cached struct, so invalidate before
  // returning so the next ingest batch picks up the change.
  await cache.remove(`${PROJECT_CACHE_KEY}:${projectId}`);

  return { success: true };
}

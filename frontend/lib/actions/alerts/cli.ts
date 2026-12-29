import { and, asc, eq, inArray } from "drizzle-orm";
import { z } from "zod/v4";

import { type Filter, FilterSchema } from "@/lib/actions/common/filter-schemas";
import { type InternalClaims } from "@/lib/api/internal";
import { ALERT_FILTERS_CACHE_KEY, cache } from "@/lib/cache.ts";
import { db } from "@/lib/db/drizzle";
import { alertFilters, alerts, alertTargets, signals } from "@/lib/db/migrations/schema";
import { type SignalField } from "@/lib/signals/fields";

import { type AlertCaller, assertNotifyMeAllowed, namedEmailTargets, ownEmail } from "./email-targets";
import { alertFilterProblem } from "./filter-fields";
import {
  AlertApiError,
  alertCaller,
  RecipientFields,
  type ResolvedSlackChannel,
  resolveMemberEmails,
  resolveSlackChannels,
} from "./recipients";
import { ALERT_TARGET_TYPE, ALERT_TYPE, type AlertMetadata, type AlertType } from "./types";

// The alert write API (`/api/internal/projects/:projectId/alerts`, reached through app-server's
// `/v1/alerts` with a project API key or a user token). It writes the same rows as the settings
// form. Reads go through SQL (`alerts`, `alert_targets`, `alert_filters`).

// A severity's index is its stored level (`metadata.severities`).
const SEVERITIES = ["info", "warning", "critical"] as const;
type Severity = (typeof SEVERITIES)[number];

const FilterGroupsSchema = z.array(z.array(FilterSchema));

const UpdateAlertBodySchema = z.object({
  name: z.string().nullish(),
  severities: z.array(z.enum(SEVERITIES)).nullish(),
  skipSimilar: z.boolean().nullish(),
  disabled: z.boolean().nullish(),
  ...RecipientFields,
  filters: FilterGroupsSchema.nullish(),
});

const CreateAlertBodySchema = UpdateAlertBodySchema.extend({
  signalId: z.guid(),
  type: z.enum([ALERT_TYPE.SIGNAL_EVENT, ALERT_TYPE.NEW_CLUSTER]).nullish(),
});

export interface CliAlert {
  id: string;
  name: string;
  type: string;
  signalId: string;
  signalName: string | null;
  /** Empty for NEW_CLUSTER alerts. */
  severities: Severity[];
  skipSimilar: boolean;
  disabled: boolean;
  /** Whether the caller's email is a target; always false for a project API key. */
  notifyMe: boolean;
  /** Every email target. Left out of answers to requests that predate `emails` (see `showEmails`). */
  emails?: string[];
  slackChannels: { channelId: string; channelName: string | null }[];
  filters: Filter[][];
  createdAt: string;
}

export interface CliAlertContext {
  projectId: string;
  caller: AlertCaller;
}

/** The context for a write as the caller app-server authorized: a user, whose email backs `notifyMe`, or a key. */
export async function cliAlertContext(projectId: string, claims: InternalClaims): Promise<CliAlertContext> {
  return { projectId, caller: await alertCaller(claims) };
}

type Tx = Parameters<Parameters<typeof db.transaction>[0]>[0];

/** Older CLIs never send `emails` and keep the answer they know; a key has no `notifyMe` to read instead. */
function showEmails(ctx: CliAlertContext, body: { emails?: string[] | null }): boolean {
  return ctx.caller === null || body.emails != null;
}

async function getCliAlert(ctx: CliAlertContext, alertId: string, withEmails: boolean): Promise<CliAlert> {
  const [alert] = await queryAlerts(ctx, and(eq(alerts.projectId, ctx.projectId), eq(alerts.id, alertId)));
  if (!alert) throw new AlertApiError("Alert not found", 404);
  if (withEmails) return alert;
  const { emails: _, ...rest } = alert;
  return rest;
}

export async function createCliAlert(ctx: CliAlertContext, input: unknown): Promise<CliAlert> {
  const body = CreateAlertBodySchema.parse(input);
  const type = body.type ?? ALERT_TYPE.SIGNAL_EVENT;
  const signal = await getSignal(ctx.projectId, body.signalId);
  if (!signal) throw new AlertApiError("Signal not found", 404);

  const name = body.name == null ? `${signal.name} alert` : validateName(body.name);
  const metadata = buildMetadata(
    type,
    {
      // A new SIGNAL_EVENT alert defaults to critical only. NEW_CLUSTER has no severities.
      severities: body.severities ?? (type === ALERT_TYPE.SIGNAL_EVENT ? ["critical"] : undefined),
      skipSimilar: body.skipSimilar ?? undefined,
      disabled: body.disabled ?? undefined,
    },
    {}
  );
  const filters = body.filters ? validateFilters(type, body.filters, signal.fields as SignalField[]) : [];
  const slack = await resolveSlackChannels(ctx.projectId, body.slackChannels ?? []);
  const named = body.emails == null ? null : await resolveMemberEmails(ctx.projectId, body.emails);
  const emails = namedEmailTargets({ caller: ctx.caller, named, notifyMe: body.notifyMe });

  const alertId = await db.transaction(async (tx) => {
    const [alert] = await tx
      .insert(alerts)
      .values({ projectId: ctx.projectId, name, type, sourceId: body.signalId, metadata })
      .returning({ id: alerts.id });
    await insertTargets(tx, ctx.projectId, alert.id, slack, emails);
    await insertFilters(tx, ctx.projectId, alert.id, filters);
    return alert.id;
  });

  return getCliAlert(ctx, alertId, showEmails(ctx, body));
}

/**
 * A partial patch: omitted fields keep their stored value. `emails`, `slackChannels` and `filters` replace the
 * whole list; `notifyMe` alone only adds or removes the caller.
 */
export async function updateCliAlert(ctx: CliAlertContext, alertId: string, input: unknown): Promise<CliAlert> {
  const body = UpdateAlertBodySchema.parse(input);
  if (Object.values(body).every((v) => v == null)) {
    // Users keep the text older CLIs show; a key can't pass notifyMe, so it is pointed at emails.
    const recipient = ctx.caller === null ? "emails" : "notifyMe";
    throw new AlertApiError(
      `Nothing to update. Pass at least one of name, severities, skipSimilar, disabled, ${recipient}, slackChannels, filters.`,
      400
    );
  }
  const name = body.name == null ? undefined : validateName(body.name);
  // Slack lookups are network calls, so they run before the row lock is taken.
  const slack = body.slackChannels == null ? null : await resolveSlackChannels(ctx.projectId, body.slackChannels);
  assertNotifyMeAllowed(ctx.caller, body.notifyMe);
  const named = body.emails == null ? null : await resolveMemberEmails(ctx.projectId, body.emails);
  const own = body.notifyMe == null ? null : body.notifyMe ? ownEmail(ctx.caller) : (ctx.caller?.email ?? null);

  await db.transaction(async (tx) => {
    const [stored] = await tx
      .select({ type: alerts.type, sourceId: alerts.sourceId, metadata: alerts.metadata })
      .from(alerts)
      .where(and(eq(alerts.id, alertId), eq(alerts.projectId, ctx.projectId)))
      .for("update");
    if (!stored) throw new AlertApiError("Alert not found", 404);
    const type = stored.type as AlertType;

    const metadata = buildMetadata(
      type,
      {
        severities: body.severities ?? undefined,
        skipSimilar: body.skipSimilar ?? undefined,
        disabled: body.disabled ?? undefined,
      },
      (stored.metadata as AlertMetadata) ?? {}
    );
    let filters: Filter[][] | null = null;
    if (body.filters != null) {
      const signal = await getSignal(ctx.projectId, stored.sourceId);
      if (!signal) {
        throw new AlertApiError("The alert's signal no longer exists, so its filters can't be checked", 400);
      }
      filters = validateFilters(type, body.filters, signal.fields as SignalField[]);
    }

    await tx
      .update(alerts)
      .set({ metadata, ...(name !== undefined && { name }) })
      .where(and(eq(alerts.id, alertId), eq(alerts.projectId, ctx.projectId)));
    if (slack) {
      await tx.delete(alertTargets).where(targetsOf(ctx.projectId, alertId, ALERT_TARGET_TYPE.SLACK));
    }
    if (named) {
      await tx.delete(alertTargets).where(targetsOf(ctx.projectId, alertId, ALERT_TARGET_TYPE.EMAIL));
    } else if (own) {
      // Delete then re-insert so `notifyMe: true` is idempotent.
      await tx
        .delete(alertTargets)
        .where(and(targetsOf(ctx.projectId, alertId, ALERT_TARGET_TYPE.EMAIL), eq(alertTargets.email, own)));
    }
    const emails = new Set([...(named ?? []), ...(body.notifyMe && own ? [own] : [])]);
    await insertTargets(tx, ctx.projectId, alertId, slack ?? [], [...emails]);
    if (filters) {
      await tx
        .delete(alertFilters)
        .where(and(eq(alertFilters.projectId, ctx.projectId), eq(alertFilters.alertId, alertId)));
      await insertFilters(tx, ctx.projectId, alertId, filters);
    }
  });

  await cache.remove(`${ALERT_FILTERS_CACHE_KEY}:${ctx.projectId}:${alertId}`);
  return getCliAlert(ctx, alertId, showEmails(ctx, body));
}

export async function deleteCliAlert(ctx: CliAlertContext, alertId: string): Promise<void> {
  const deleted = await db
    .delete(alerts)
    .where(and(eq(alerts.id, alertId), eq(alerts.projectId, ctx.projectId)))
    .returning({ id: alerts.id });
  if (deleted.length === 0) throw new AlertApiError("Alert not found", 404);
  await cache.remove(`${ALERT_FILTERS_CACHE_KEY}:${ctx.projectId}:${alertId}`);
}

async function queryAlerts(ctx: CliAlertContext, where: ReturnType<typeof and>): Promise<CliAlert[]> {
  const rows = await db
    .select({
      id: alerts.id,
      name: alerts.name,
      type: alerts.type,
      signalId: alerts.sourceId,
      signalName: signals.name,
      metadata: alerts.metadata,
      createdAt: alerts.createdAt,
    })
    .from(alerts)
    .leftJoin(signals, and(eq(alerts.sourceId, signals.id), eq(signals.projectId, alerts.projectId)))
    .where(where)
    .orderBy(asc(alerts.createdAt));
  if (rows.length === 0) return [];

  const ids = rows.map((r) => r.id);
  const [targets, filters] = await Promise.all([
    db
      .select()
      .from(alertTargets)
      .where(and(eq(alertTargets.projectId, ctx.projectId), inArray(alertTargets.alertId, ids))),
    db
      .select({ alertId: alertFilters.alertId, value: alertFilters.value })
      .from(alertFilters)
      .where(and(eq(alertFilters.projectId, ctx.projectId), inArray(alertFilters.alertId, ids)))
      .orderBy(asc(alertFilters.createdAt)),
  ]);

  return rows.map((row) => {
    const metadata = (row.metadata as AlertMetadata) ?? {};
    const own = targets.filter((t) => t.alertId === row.id);
    const emails = own.flatMap((t) => (t.type === ALERT_TARGET_TYPE.EMAIL && t.email ? [t.email] : []));
    return {
      id: row.id,
      name: row.name,
      type: row.type,
      signalId: row.signalId,
      signalName: row.signalName,
      severities: row.type === ALERT_TYPE.SIGNAL_EVENT ? storedSeverities(metadata) : [],
      skipSimilar: metadata.skipSimilar === true,
      disabled: metadata.disabled === true,
      notifyMe: ctx.caller?.email != null && emails.includes(ctx.caller.email),
      emails,
      slackChannels: own
        .filter((t) => t.type === ALERT_TARGET_TYPE.SLACK && t.channelId)
        .map((t) => ({ channelId: t.channelId!, channelName: t.channelName })),
      filters: filters.filter((f) => f.alertId === row.id).map((f) => f.value as Filter[]),
      createdAt: row.createdAt,
    };
  });
}

async function getSignal(projectId: string, signalId: string) {
  const [signal] = await db
    .select({ name: signals.name, fields: signals.fields })
    .from(signals)
    .where(and(eq(signals.id, signalId), eq(signals.projectId, projectId)))
    .limit(1);
  return signal;
}

function targetsOf(projectId: string, alertId: string, type: string) {
  return and(eq(alertTargets.projectId, projectId), eq(alertTargets.alertId, alertId), eq(alertTargets.type, type));
}

async function insertTargets(
  tx: Tx,
  projectId: string,
  alertId: string,
  slack: ResolvedSlackChannel[],
  emails: string[]
) {
  const rows: (typeof alertTargets.$inferInsert)[] = slack.map(({ integrationId, channel }) => ({
    alertId,
    projectId,
    type: ALERT_TARGET_TYPE.SLACK,
    integrationId,
    channelId: channel.id,
    channelName: channel.name,
  }));
  rows.push(...emails.map((email) => ({ alertId, projectId, type: ALERT_TARGET_TYPE.EMAIL, email })));
  if (rows.length > 0) await tx.insert(alertTargets).values(rows);
}

async function insertFilters(tx: Tx, projectId: string, alertId: string, groups: Filter[][]) {
  if (groups.length > 0) {
    await tx.insert(alertFilters).values(groups.map((value) => ({ projectId, alertId, value })));
  }
}

function validateName(name: string): string {
  const trimmed = name.trim();
  if (!trimmed) throw new AlertApiError("name must not be blank", 400);
  return trimmed;
}

interface MetadataPatch {
  severities?: Severity[];
  skipSimilar?: boolean;
  disabled?: boolean;
}

/** Merges the patch over the stored metadata. `skipSimilar` / `disabled` are only stored when true. */
function buildMetadata(type: AlertType, patch: MetadataPatch, stored: AlertMetadata): AlertMetadata {
  const metadata: AlertMetadata = { ...stored };
  if (type === ALERT_TYPE.SIGNAL_EVENT) {
    if (patch.severities) {
      const levels = [...new Set(patch.severities.map((s) => SEVERITIES.indexOf(s)))].sort((a, b) => a - b);
      if (levels.length === 0) {
        throw new AlertApiError("severities must list at least one of info, warning, critical", 400);
      }
      metadata.severities = levels;
    }
    if (patch.skipSimilar !== undefined) setFlag(metadata, "skipSimilar", patch.skipSimilar);
  } else if (patch.severities || patch.skipSimilar !== undefined) {
    throw new AlertApiError("severities and skipSimilar only apply to SIGNAL_EVENT alerts", 400);
  }
  if (patch.disabled !== undefined) setFlag(metadata, "disabled", patch.disabled);
  return metadata;
}

function setFlag(metadata: AlertMetadata, key: string, value: boolean) {
  if (value) metadata[key] = true;
  else delete metadata[key];
}

/** Absent means critical only, as the event pipeline reads it. */
function storedSeverities(metadata: AlertMetadata): Severity[] {
  const levels: unknown = metadata.severities;
  if (!Array.isArray(levels)) return ["critical"];
  return levels.flatMap((l) => (typeof l === "number" && SEVERITIES[l] ? [SEVERITIES[l]] : []));
}

/** Filters run against the signal's extracted payload, so each must be able to match one of its output fields. */
function validateFilters(type: AlertType, groups: Filter[][], fields: SignalField[]): Filter[][] {
  if (type !== ALERT_TYPE.SIGNAL_EVENT && groups.length > 0) {
    throw new AlertApiError("filters only apply to SIGNAL_EVENT alerts", 400);
  }
  const problem = alertFilterProblem(groups, fields);
  if (problem) throw new AlertApiError(problem, 400);
  return groups;
}

import { and, eq, inArray } from "drizzle-orm";
import { z } from "zod/v4";

import { ApiError, NotFoundError } from "@/lib/api/errors";
import { ALERT_FILTERS_CACHE_KEY, cache } from "@/lib/cache.ts";
import { db } from "@/lib/db/drizzle";
import { alerts, alertTargets, projects, signals } from "@/lib/db/migrations/schema";

import { type AlertMetadata, type AlertTarget, type AlertType, type AlertWithDetails } from "./types";

const TargetSchema = z.object({
  type: z.string(),
  integrationId: z.guid().optional(),
  channelId: z.string().optional(),
  channelName: z.string().optional(),
  email: z.email().optional(),
});

const SignalEventMetadataSchema = z.object({
  severities: z.array(z.number().int().min(0).max(2)).nonempty(),
  skipSimilar: z.boolean().optional(),
  disabled: z.boolean().optional(),
});

const NewClusterMetadataSchema = z.object({ disabled: z.boolean().optional() }).strict();

// NEW_CLUSTER alerts ignore metadata; SIGNAL_EVENT alerts require severities + optional skipSimilar.
const buildMetadataValidator = (type: "SIGNAL_EVENT" | "NEW_CLUSTER", metadata: unknown) => {
  if (type === "SIGNAL_EVENT") {
    const parsed = SignalEventMetadataSchema.parse(metadata ?? {});
    const dedupedSeverities = Array.from(new Set(parsed.severities)).sort((a, b) => a - b);
    return { ...parsed, severities: dedupedSeverities };
  }
  return NewClusterMetadataSchema.parse(metadata ?? {});
};

const CreateAlertSchema = z.object({
  projectId: z.guid(),
  name: z.string().min(1),
  type: z.enum(["SIGNAL_EVENT", "NEW_CLUSTER"]),
  sourceId: z.guid(),
  targets: z.array(TargetSchema),
  metadata: z.unknown().optional(),
});

const UpdateAlertSchema = z.object({
  alertId: z.guid(),
  projectId: z.guid(),
  name: z.string().min(1),
  type: z.enum(["SIGNAL_EVENT", "NEW_CLUSTER"]),
  sourceId: z.guid(),
  targets: z.array(TargetSchema),
  userEmail: z.string().optional(),
  metadata: z.unknown().optional(),
});

const DeleteAlertSchema = z.object({
  alertId: z.guid(),
  projectId: z.guid(),
});

const SetAlertDisabledSchema = z.object({
  alertId: z.guid(),
  projectId: z.guid(),
  disabled: z.boolean(),
});

// sourceId is caller input, so it must name a signal of the alert's own project.
async function assertSignalInProject(projectId: string, signalId: string) {
  const [signal] = await db
    .select({ id: signals.id })
    .from(signals)
    .where(and(eq(signals.id, signalId), eq(signals.projectId, projectId)))
    .limit(1);
  if (!signal) throw new NotFoundError("Signal not found.");
}

export async function getAlerts(projectId: string, userEmail?: string): Promise<AlertWithDetails[]> {
  const [project] = await db
    .select({ id: projects.id, name: projects.name })
    .from(projects)
    .where(eq(projects.id, projectId))
    .limit(1);

  if (!project) return [];

  const alertRows = await db
    .select({
      id: alerts.id,
      name: alerts.name,
      type: alerts.type,
      sourceId: alerts.sourceId,
      signalName: signals.name,
      projectId: alerts.projectId,
      createdAt: alerts.createdAt,
      metadata: alerts.metadata,
    })
    .from(alerts)
    .leftJoin(signals, and(eq(alerts.sourceId, signals.id), eq(signals.projectId, alerts.projectId)))
    .where(eq(alerts.projectId, projectId))
    .orderBy(alerts.createdAt);

  if (alertRows.length === 0) return [];

  const alertIds = alertRows.map((a) => a.id);

  const targetRows = await db
    .select({
      id: alertTargets.id,
      alertId: alertTargets.alertId,
      type: alertTargets.type,
      integrationId: alertTargets.integrationId,
      channelId: alertTargets.channelId,
      channelName: alertTargets.channelName,
      email: alertTargets.email,
    })
    .from(alertTargets)
    .where(inArray(alertTargets.alertId, alertIds));

  const targetsByAlert = new Map<string, AlertTarget[]>();
  for (const t of targetRows) {
    // Only include the current user's own email target; never expose other members' emails.
    // If userEmail is unknown, strip all email targets as a safeguard.
    if (t.type === "EMAIL" && (!userEmail || t.email !== userEmail)) continue;
    const list = targetsByAlert.get(t.alertId) ?? [];
    list.push({
      id: t.id,
      type: t.type,
      integrationId: t.integrationId,
      channelId: t.channelId,
      channelName: t.channelName,
      email: t.email,
    });
    targetsByAlert.set(t.alertId, list);
  }

  return alertRows.map((a) => ({
    ...a,
    type: a.type as AlertType,
    signalName: a.signalName,
    projectName: project.name,
    targets: targetsByAlert.get(a.id) ?? [],
    metadata: (a.metadata as AlertMetadata) ?? {},
  }));
}

export async function createAlert(input: z.infer<typeof CreateAlertSchema>) {
  const { projectId, name, type, sourceId, targets, metadata } = CreateAlertSchema.parse(input);
  const validatedMetadata = buildMetadataValidator(type, metadata);
  await assertSignalInProject(projectId, sourceId);

  return await db.transaction(async (tx) => {
    const [alert] = await tx
      .insert(alerts)
      .values({ projectId, name, type, sourceId, metadata: validatedMetadata })
      .returning({ id: alerts.id });

    if (targets.length > 0) {
      await tx.insert(alertTargets).values(
        targets.map((t) => ({
          alertId: alert.id,
          projectId,
          type: t.type,
          integrationId: t.integrationId ?? null,
          channelId: t.channelId ?? null,
          channelName: t.channelName ?? null,
          email: t.email ?? null,
        }))
      );
    }

    return alert;
  });
}

async function updateAlert(input: z.infer<typeof UpdateAlertSchema>) {
  const { alertId, projectId, name, type, sourceId, targets, userEmail, metadata } = UpdateAlertSchema.parse(input);
  const validatedMetadata = buildMetadataValidator(type, metadata);
  await assertSignalInProject(projectId, sourceId);

  const result = await db.transaction(async (tx) => {
    const updated = await tx
      .update(alerts)
      .set({ name, type, sourceId, metadata: validatedMetadata })
      .where(and(eq(alerts.id, alertId), eq(alerts.projectId, projectId)))
      .returning({ id: alerts.id });
    if (updated.length === 0) throw new NotFoundError("Alert not found.");

    // Fetch existing email targets belonging to OTHER users so we can preserve them.
    // The frontend only manages the current user's own email target + Slack targets.
    const existingTargets = await tx
      .select({
        id: alertTargets.id,
        type: alertTargets.type,
        integrationId: alertTargets.integrationId,
        channelId: alertTargets.channelId,
        channelName: alertTargets.channelName,
        email: alertTargets.email,
      })
      .from(alertTargets)
      .where(and(eq(alertTargets.alertId, alertId), eq(alertTargets.projectId, projectId)));

    // When userEmail is known, preserve other users' email targets.
    // When userEmail is unknown, preserve ALL email targets as a safeguard.
    const preservedEmailTargets = existingTargets.filter(
      (t) => t.type === "EMAIL" && (!userEmail || t.email !== userEmail)
    );

    await tx.delete(alertTargets).where(and(eq(alertTargets.alertId, alertId), eq(alertTargets.projectId, projectId)));

    const allTargets = [
      ...targets.map((t) => ({
        alertId,
        projectId,
        type: t.type,
        integrationId: t.integrationId ?? null,
        channelId: t.channelId ?? null,
        channelName: t.channelName ?? null,
        email: t.email ?? null,
      })),
      ...preservedEmailTargets.map((t) => ({
        alertId,
        projectId,
        type: t.type,
        integrationId: t.integrationId ?? null,
        channelId: t.channelId ?? null,
        channelName: t.channelName ?? null,
        email: t.email,
      })),
    ];

    if (allTargets.length > 0) {
      await tx.insert(alertTargets).values(allTargets);
    }

    return { id: alertId };
  });

  await cache.remove(`${ALERT_FILTERS_CACHE_KEY}:${projectId}:${alertId}`);

  return result;
}

async function setAlertDisabled(input: z.infer<typeof SetAlertDisabledSchema>) {
  const { alertId, projectId, disabled } = SetAlertDisabledSchema.parse(input);

  const [existing] = await db
    .select({ metadata: alerts.metadata })
    .from(alerts)
    .where(and(eq(alerts.id, alertId), eq(alerts.projectId, projectId)))
    .limit(1);

  if (!existing) throw new Error("Alert not found.");

  const nextMetadata: AlertMetadata = { ...((existing.metadata as AlertMetadata) ?? {}) };
  if (disabled) {
    nextMetadata.disabled = true;
  } else {
    delete nextMetadata.disabled;
  }

  await db
    .update(alerts)
    .set({ metadata: nextMetadata })
    .where(and(eq(alerts.id, alertId), eq(alerts.projectId, projectId)));

  await cache.remove(`${ALERT_FILTERS_CACHE_KEY}:${projectId}:${alertId}`);

  return { id: alertId, disabled };
}

export class AlertEmailTargetError extends ApiError {
  constructor() {
    super("Cannot set alert email targets for other users.", 403);
    this.name = "AlertEmailTargetError";
  }
}

// Single dispatch point for PATCH /alerts/:id, keyed on `body.action` (defaults to "update").
export async function patchAlert(input: {
  projectId: string;
  alertId: string;
  userEmail?: string;
  body: Record<string, any>;
}) {
  const { projectId, alertId, userEmail, body } = input;

  switch (body?.action ?? "update") {
    case "toggleDisabled":
      return setAlertDisabled({ alertId, projectId, disabled: body.disabled });
    case "update": {
      const emailTargets = (body.targets ?? []).filter((t: { type: string; email?: string }) => t.type === "EMAIL");
      if (userEmail && emailTargets.some((t: { email?: string }) => t.email && t.email !== userEmail)) {
        throw new AlertEmailTargetError();
      }
      // updateAlert re-validates via zod; body is untyped JSON so cast to its input shape.
      return updateAlert({ ...body, projectId, alertId, userEmail } as Parameters<typeof updateAlert>[0]);
    }
    default:
      throw new Error(`Unknown alert action: ${body?.action}`);
  }
}

export async function deleteAlert(input: z.infer<typeof DeleteAlertSchema>) {
  const { alertId, projectId } = DeleteAlertSchema.parse(input);
  await db.delete(alerts).where(and(eq(alerts.id, alertId), eq(alerts.projectId, projectId)));

  await cache.remove(`${ALERT_FILTERS_CACHE_KEY}:${projectId}:${alertId}`);

  return { success: true };
}

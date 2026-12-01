import { and, eq, inArray, not, notInArray } from "drizzle-orm";
import { z } from "zod/v4";

import { ApiError } from "@/lib/api/errors";
import { db } from "@/lib/db/drizzle";
import { projects, reportProjects, reports, reportTargetProjects, reportTargets } from "@/lib/db/migrations/schema";

import {
  getReportLabel,
  REPORT_TARGET_TYPE,
  type ReportTargetRow,
  type ReportType,
  type ReportWithDetails,
} from "./types";

type Transaction = Parameters<Parameters<typeof db.transaction>[0]>[0];

// The projects a target receives; null means every project in the report, including future ones.
const TargetProjectIdsSchema = z.array(z.guid()).min(1).nullable();

const OptInSchema = z.object({
  reportId: z.guid(),
  workspaceId: z.guid(),
  email: z.email(),
  // Omitted keeps an existing subscription's projects (all projects for a new one).
  projectIds: TargetProjectIdsSchema.optional(),
});

const OptOutSchema = z.object({
  reportId: z.guid(),
  workspaceId: z.guid(),
  email: z.email(),
});

const SetEmailSubscriptionsSchema = z.object({
  workspaceId: z.guid(),
  email: z.email(),
  subscribedReportIds: z.array(z.guid()),
});

const SetSlackTargetsSchema = z.object({
  reportId: z.uuid(),
  workspaceId: z.uuid(),
  integrationId: z.uuid(),
  channels: z.array(
    z.object({ id: z.string().min(1), name: z.string(), projectIds: TargetProjectIdsSchema.default(null) })
  ),
});

// Drops ids outside the workspace. A selection left empty would silence the target, so it is rejected.
const resolveTargetProjectIds = async (
  tx: Transaction,
  workspaceId: string,
  projectIds: (string[] | null)[]
): Promise<(string[] | null)[]> => {
  const requested = [...new Set(projectIds.flatMap((ids) => ids ?? []))];
  if (requested.length === 0) return projectIds;

  const valid = new Set(
    (
      await tx
        .select({ id: projects.id })
        .from(projects)
        .where(and(eq(projects.workspaceId, workspaceId), inArray(projects.id, requested)))
    ).map((p) => p.id)
  );

  return projectIds.map((ids) => {
    if (ids === null) return null;
    const resolved = [...new Set(ids)].filter((id) => valid.has(id));
    if (resolved.length === 0) {
      throw new ApiError("Select at least one project from this workspace.", 400);
    }
    return resolved;
  });
};

// all_projects is explicit rather than "no rows" so that deleting a target's last selected
// project silences it instead of widening it to every project.
const replaceTargetProjects = async (tx: Transaction, targetId: string, projectIds: string[] | null) => {
  await tx
    .update(reportTargets)
    .set({ allProjects: projectIds === null })
    .where(eq(reportTargets.id, targetId));
  await tx.delete(reportTargetProjects).where(eq(reportTargetProjects.targetId, targetId));
  if (projectIds !== null) {
    await tx.insert(reportTargetProjects).values(projectIds.map((projectId) => ({ targetId, projectId })));
  }
};

const SetExcludedProjectsSchema = z.object({
  reportId: z.uuid(),
  workspaceId: z.uuid(),
  excludedProjectIds: z.array(z.uuid()),
});

export async function getReports(workspaceId: string, userEmail?: string): Promise<ReportWithDetails[]> {
  const reportRows = await db
    .select({
      id: reports.id,
      type: reports.type,
      workspaceId: reports.workspaceId,
      createdAt: reports.createdAt,
      weekdays: reports.weekdays,
      hour: reports.hour,
    })
    .from(reports)
    .where(eq(reports.workspaceId, workspaceId))
    .orderBy(reports.createdAt);

  if (reportRows.length === 0) return [];

  const targetRows = await db
    .select({
      id: reportTargets.id,
      reportId: reportTargets.reportId,
      type: reportTargets.type,
      email: reportTargets.email,
      channelId: reportTargets.channelId,
      channelName: reportTargets.channelName,
      allProjects: reportTargets.allProjects,
    })
    .from(reportTargets)
    .where(eq(reportTargets.workspaceId, workspaceId));

  const scopedTargetIds = targetRows.filter((t) => !t.allProjects).map((t) => t.id);
  const targetProjectRows =
    scopedTargetIds.length > 0
      ? await db
          .select({ targetId: reportTargetProjects.targetId, projectId: reportTargetProjects.projectId })
          .from(reportTargetProjects)
          .where(inArray(reportTargetProjects.targetId, scopedTargetIds))
      : [];

  const projectIdsByTarget = new Map<string, string[]>();
  for (const row of targetProjectRows) {
    projectIdsByTarget.set(row.targetId, [...(projectIdsByTarget.get(row.targetId) ?? []), row.projectId]);
  }

  const excludedRows = await db
    .select({ reportId: reportProjects.reportId, projectId: reportProjects.projectId })
    .from(reportProjects)
    .where(
      and(
        inArray(
          reportProjects.reportId,
          reportRows.map((r) => r.id)
        ),
        not(reportProjects.enabled)
      )
    );

  const excludedByReport = new Map<string, string[]>();
  for (const row of excludedRows) {
    excludedByReport.set(row.reportId, [...(excludedByReport.get(row.reportId) ?? []), row.projectId]);
  }

  const targetsByReport = new Map<string, ReportTargetRow[]>();
  for (const t of targetRows) {
    // Only include the current user's own email target; never expose other members' emails.
    // If userEmail is unknown, strip all email targets as a safeguard.
    if (t.type === REPORT_TARGET_TYPE.EMAIL && (!userEmail || t.email !== userEmail)) continue;
    const list = targetsByReport.get(t.reportId) ?? [];
    list.push({
      id: t.id,
      type: t.type,
      email: t.email,
      channelId: t.channelId,
      channelName: t.channelName,
      projectIds: t.allProjects ? null : (projectIdsByTarget.get(t.id) ?? []),
    });
    targetsByReport.set(t.reportId, list);
  }

  return reportRows.map((r) => {
    const reportType = r.type as ReportType;
    return {
      id: r.id,
      reportType,
      label: getReportLabel({ weekdays: r.weekdays, hour: r.hour }),
      workspaceId: r.workspaceId,
      createdAt: r.createdAt,
      schedule: { weekdays: r.weekdays, hour: r.hour },
      targets: targetsByReport.get(r.id) ?? [],
      excludedProjectIds: excludedByReport.get(r.id) ?? [],
    };
  });
}

// Subscribes the email, or updates the projects of an existing subscription.
export async function optInReport(input: z.infer<typeof OptInSchema>) {
  const { reportId, workspaceId, email, projectIds } = OptInSchema.parse(input);

  return await db.transaction(async (tx) => {
    const [resolvedProjectIds] =
      projectIds === undefined ? [undefined] : await resolveTargetProjectIds(tx, workspaceId, [projectIds]);

    const [existing] = await tx
      .select({ id: reportTargets.id })
      .from(reportTargets)
      .where(
        and(
          eq(reportTargets.reportId, reportId),
          eq(reportTargets.workspaceId, workspaceId),
          eq(reportTargets.email, email)
        )
      )
      .limit(1);

    const targetId =
      existing?.id ??
      (
        await tx
          .insert(reportTargets)
          .values({ workspaceId, reportId, type: REPORT_TARGET_TYPE.EMAIL, email })
          .returning({ id: reportTargets.id })
      )[0].id;

    if (resolvedProjectIds !== undefined) {
      await replaceTargetProjects(tx, targetId, resolvedProjectIds);
    }

    return { success: true, alreadySubscribed: !!existing };
  });
}

export async function optOutReport(input: z.infer<typeof OptOutSchema>) {
  const { reportId, workspaceId, email } = OptOutSchema.parse(input);

  await db
    .delete(reportTargets)
    .where(
      and(
        eq(reportTargets.reportId, reportId),
        eq(reportTargets.workspaceId, workspaceId),
        eq(reportTargets.email, email)
      )
    );

  return { success: true };
}

// Overwrites the caller's email subscriptions across all reports in the workspace: drops any
// not in `subscribedReportIds` and adds the missing ones. Kept subscriptions keep their projects.
export async function setEmailSubscriptions(input: z.infer<typeof SetEmailSubscriptionsSchema>) {
  const { workspaceId, email, subscribedReportIds } = SetEmailSubscriptionsSchema.parse(input);

  return await db.transaction(async (tx) => {
    const workspaceReports = await tx
      .select({ id: reports.id })
      .from(reports)
      .where(eq(reports.workspaceId, workspaceId));
    const validIds = workspaceReports.map((r) => r.id);
    const targetIds = subscribedReportIds.filter((id) => validIds.includes(id));

    const emailTargets = and(
      eq(reportTargets.workspaceId, workspaceId),
      eq(reportTargets.type, REPORT_TARGET_TYPE.EMAIL),
      eq(reportTargets.email, email)
    );

    await tx
      .delete(reportTargets)
      .where(and(emailTargets, targetIds.length > 0 ? notInArray(reportTargets.reportId, targetIds) : undefined));

    const kept = new Set(
      (await tx.select({ reportId: reportTargets.reportId }).from(reportTargets).where(emailTargets)).map(
        (t) => t.reportId
      )
    );
    const missing = targetIds.filter((id) => !kept.has(id));

    if (missing.length > 0) {
      await tx.insert(reportTargets).values(
        missing.map((reportId) => ({
          workspaceId,
          reportId,
          type: REPORT_TARGET_TYPE.EMAIL,
          email,
        }))
      );
    }

    return { success: true, subscribed: targetIds.length };
  });
}

// Replace ALL Slack targets for a report with the provided channel set.
// Pass an empty `channels` array to remove every Slack target.
export async function setSlackTargets(input: z.infer<typeof SetSlackTargetsSchema>) {
  const { reportId, workspaceId, integrationId, channels } = SetSlackTargetsSchema.parse(input);

  return await db.transaction(async (tx) => {
    await tx
      .delete(reportTargets)
      .where(
        and(
          eq(reportTargets.reportId, reportId),
          eq(reportTargets.workspaceId, workspaceId),
          eq(reportTargets.type, REPORT_TARGET_TYPE.SLACK)
        )
      );

    const uniqueChannels = [...new Map(channels.map((c) => [c.id, c])).values()];
    if (uniqueChannels.length > 0) {
      const resolved = await resolveTargetProjectIds(
        tx,
        workspaceId,
        uniqueChannels.map((c) => c.projectIds)
      );
      const projectIdsByChannel = new Map(uniqueChannels.map((c, i) => [c.id, resolved[i]]));

      const inserted = await tx
        .insert(reportTargets)
        .values(
          uniqueChannels.map((c) => ({
            workspaceId,
            reportId,
            type: REPORT_TARGET_TYPE.SLACK,
            integrationId,
            channelId: c.id,
            channelName: c.name,
            allProjects: projectIdsByChannel.get(c.id) === null,
          }))
        )
        .returning({ id: reportTargets.id, channelId: reportTargets.channelId });

      const links = inserted.flatMap((target) =>
        (projectIdsByChannel.get(target.channelId!) ?? []).map((projectId) => ({ targetId: target.id, projectId }))
      );
      if (links.length > 0) {
        await tx.insert(reportTargetProjects).values(links);
      }
    }

    return { success: true };
  });
}

// Replace the set of projects left out of a report. Ids outside the workspace are dropped.
// Rows are flipped rather than deleted so they can carry other per-project report settings.
export async function setExcludedProjects(input: z.infer<typeof SetExcludedProjectsSchema>) {
  const { reportId, workspaceId, excludedProjectIds } = SetExcludedProjectsSchema.parse(input);

  return await db.transaction(async (tx) => {
    const [report] = await tx
      .select({ id: reports.id })
      .from(reports)
      .where(and(eq(reports.id, reportId), eq(reports.workspaceId, workspaceId)));

    if (!report) {
      throw new Error("Report not found.");
    }

    const excludedIds =
      excludedProjectIds.length > 0
        ? (
            await tx
              .select({ id: projects.id })
              .from(projects)
              .where(and(eq(projects.workspaceId, workspaceId), inArray(projects.id, excludedProjectIds)))
          ).map((p) => p.id)
        : [];

    await tx
      .update(reportProjects)
      .set({ enabled: true })
      .where(
        and(
          eq(reportProjects.reportId, reportId),
          not(reportProjects.enabled),
          excludedIds.length > 0 ? notInArray(reportProjects.projectId, excludedIds) : undefined
        )
      );

    if (excludedIds.length > 0) {
      await tx
        .insert(reportProjects)
        .values(excludedIds.map((projectId) => ({ reportId, projectId, enabled: false })))
        .onConflictDoUpdate({
          target: [reportProjects.reportId, reportProjects.projectId],
          set: { enabled: false },
        });
    }

    return { success: true, excluded: excludedIds.length };
  });
}

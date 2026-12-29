import { and, eq, inArray, sql } from "drizzle-orm";
import { z } from "zod/v4";

import { getSlackChannels, getSlackIntegration, type SlackChannel } from "@/lib/actions/slack";
import { ApiError } from "@/lib/api/errors";
import { type InternalClaims } from "@/lib/api/internal";
import { db } from "@/lib/db/drizzle";
import { membersOfWorkspaces, projects, users } from "@/lib/db/migrations/schema";

import { type AlertCaller, matchMemberEmails, namedEmailTargets } from "./email-targets";

export class AlertApiError extends ApiError {
  constructor(message: string, status: 400 | 401 | 404) {
    super(message, status);
    this.name = "AlertApiError";
  }
}

/** Who an alert notifies, as every alert and signal write takes it. */
export const RecipientFields = {
  emails: z.array(z.string()).nullish(),
  slackChannels: z.array(z.string()).nullish(),
  notifyMe: z.boolean().nullish(),
};

export const RecipientsSchema = z.object(RecipientFields);

/** The caller app-server authorized: a user, or a project API key, which has none (null). */
export async function alertCaller(claims: InternalClaims): Promise<AlertCaller> {
  if (!claims.userId) return null;
  const [user] = await db.select({ email: users.email }).from(users).where(eq(users.id, claims.userId)).limit(1);
  if (!user) throw new AlertApiError("Unauthorized", 401);
  return { email: user.email || null };
}

/** Maps each email to the workspace member's stored address, or fails naming the ones that aren't members. */
export async function resolveMemberEmails(projectId: string, emails: string[]): Promise<string[]> {
  const wanted = emails.map((email) => email.trim().toLowerCase());
  if (wanted.length === 0) return [];
  const members = await db
    .select({ email: users.email })
    .from(users)
    .innerJoin(membersOfWorkspaces, eq(membersOfWorkspaces.userId, users.id))
    .innerJoin(projects, eq(projects.workspaceId, membersOfWorkspaces.workspaceId))
    .where(and(eq(projects.id, projectId), inArray(sql`lower(${users.email})`, wanted)));

  const { matched, unknown } = matchMemberEmails(
    emails,
    members.map((m) => m.email)
  );
  if (unknown.length > 0) {
    throw new AlertApiError(`Not members of this workspace: ${unknown.join(", ")}`, 400);
  }
  return matched;
}

export interface ResolvedSlackChannel {
  integrationId: string;
  channel: SlackChannel;
}

/** Resolves each channel id or `#name` against the workspace's Slack, deduplicated by channel id. */
export async function resolveSlackChannels(projectId: string, refs: string[]): Promise<ResolvedSlackChannel[]> {
  if (refs.length === 0) return [];
  const [project] = await db
    .select({ workspaceId: projects.workspaceId })
    .from(projects)
    .where(eq(projects.id, projectId))
    .limit(1);
  const integration = project ? await getSlackIntegration(project.workspaceId) : null;
  if (!project || !integration) {
    throw new AlertApiError(
      "Slack isn't connected to this workspace. Connect it in Settings → Integrations first.",
      400
    );
  }
  const { channels, rateLimited } = await getSlackChannels(project.workspaceId);

  const resolved: ResolvedSlackChannel[] = [];
  for (const ref of refs) {
    const name = ref.replace(/^#/, "");
    const channel = channels.find((c) => c.id === ref || c.name === name);
    if (!channel) {
      throw new AlertApiError(
        rateLimited
          ? `Slack rate-limited the channel lookup before "${ref}" was found; retry in a minute or pass the channel id`
          : `No Slack channel "${ref}" in the connected workspace (archived channels and private channels the Laminar app isn't in are not listed)`,
        400
      );
    }
    if (!resolved.some((r) => r.channel.id === channel.id)) {
      resolved.push({ integrationId: integration.id, channel });
    }
  }
  return resolved;
}

/**
 * The targets for the alerts a signal creates. The signal itself is written by app-server, which
 * asks for these first (`/api/internal/projects/:projectId/alert-recipients`).
 */
export async function resolveAlertRecipients(projectId: string, caller: AlertCaller, input: unknown) {
  const body = RecipientsSchema.parse(input);
  const named = body.emails == null ? null : await resolveMemberEmails(projectId, body.emails);
  const emails = namedEmailTargets({ caller, named, notifyMe: body.notifyMe });
  const slack = await resolveSlackChannels(projectId, body.slackChannels ?? []);
  return {
    emails,
    slackChannels: slack.map(({ integrationId, channel }) => ({
      integrationId,
      channelId: channel.id,
      channelName: channel.name,
    })),
  };
}

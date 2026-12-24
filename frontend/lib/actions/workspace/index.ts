import { and, eq, or } from "drizzle-orm";
import { z } from "zod/v4";

import { stripe } from "@/lib/actions/checkout/stripe.ts";
import {
  deleteProjectApiKeysFromCache,
  deleteProjectWorkspaceInfoFromCache,
  purgeProjectData,
} from "@/lib/actions/project";
import { parseWorkspaceSettings, resolvePrivacyMode } from "@/lib/actions/workspace/settings";
import { assertMembershipNotSsoManaged, checkUserWorkspaceRole } from "@/lib/actions/workspace/utils";
import { unsubscribeMemberFromWorkspaceNotifications } from "@/lib/actions/workspaces/subscribe";
import { ApiError, AuthorizationError, NotFoundError } from "@/lib/api/errors";
import { getServerSession } from "@/lib/auth-session";
import { invalidateMemberAccessCache } from "@/lib/authorization";
import { cache, MEMBER_ROLE_CACHE_KEY } from "@/lib/cache";
import { db } from "@/lib/db/drizzle";
import {
  membersOfWorkspaces,
  projects,
  subscriptionTiers,
  users,
  workspaceAddons,
  workspaces,
} from "@/lib/db/migrations/schema";
import { Feature, isFeatureEnabled } from "@/lib/features/features";
import {
  SSO_MANAGED_WORKSPACE_DELETION_MESSAGE,
  SSO_MANAGED_WORKSPACE_NAME_MESSAGE,
  type Workspace,
  type WorkspaceTier,
  type WorkspaceUser,
} from "@/lib/workspaces/types";

const DeleteWorkspaceSchema = z.object({
  workspaceId: z.guid(),
});

const UpdateWorkspaceSchema = z.object({
  workspaceId: z.guid(),
  name: z.string().min(1, { error: "Workspace name is required" }),
});

const GetWorkspaceSchema = z.object({
  workspaceId: z.guid(),
});

const GetWorkspaceUsersSchema = z.object({
  workspaceId: z.guid(),
});

const UpdateRoleSchema = z.object({
  workspaceId: z.guid(),
  userId: z.guid(),
  role: z.enum(["member", "admin"]),
});

const RemoveUserSchema = z.object({
  workspaceId: z.guid(),
  // Compared against ids read back from Postgres, which are lowercase.
  userId: z.guid().transform((id) => id.toLowerCase()),
});

export async function updateWorkspace(input: z.infer<typeof UpdateWorkspaceSchema>) {
  const { workspaceId, name } = UpdateWorkspaceSchema.parse(input);
  assertMembershipNotSsoManaged(SSO_MANAGED_WORKSPACE_NAME_MESSAGE);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner"] });

  const result = await db.update(workspaces).set({ name }).where(eq(workspaces.id, workspaceId));

  if (result.count === 0) {
    throw new Error("Workspace not found");
  }

  return { success: true, message: "Workspace renamed successfully" };
}

export async function deleteWorkspace(input: z.infer<typeof DeleteWorkspaceSchema>) {
  const { workspaceId } = DeleteWorkspaceSchema.parse(input);
  assertMembershipNotSsoManaged(SSO_MANAGED_WORKSPACE_DELETION_MESSAGE);

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner"] });

  const workspace = await db.query.workspaces.findFirst({
    where: eq(workspaces.id, workspaceId),
    columns: { id: true, subscriptionId: true },
  });

  if (!workspace) {
    throw new Error("Workspace not found");
  }

  const projectsInWorkspace = await db.query.projects.findMany({
    where: eq(projects.workspaceId, workspaceId),
    columns: { id: true },
    with: { projectApiKeys: { columns: { hash: true } } },
  });

  // The purge is re-runnable, so it goes first: a failure leaves the workspace and its billing intact.
  await Promise.all(projectsInWorkspace.map((project) => purgeProjectData(project.id)));

  // Cancel inside the transaction: a failed cancel rolls back the delete, and a failed delete never cancels.
  await db.transaction(async (tx) => {
    await tx.delete(workspaces).where(eq(workspaces.id, workspaceId));
    if (workspace.subscriptionId) {
      await cancelSubscriptionIfLive(workspace.subscriptionId);
    }
  });

  const apiKeyHashes = projectsInWorkspace.flatMap((p) => p.projectApiKeys.flatMap((k) => (k.hash ? [k.hash] : [])));
  await Promise.allSettled([
    deleteProjectApiKeysFromCache(apiKeyHashes),
    ...projectsInWorkspace.map((p) => deleteProjectWorkspaceInfoFromCache(p.id)),
  ]);

  return { success: true, message: "Workspace deleted successfully" };
}

// subscription_id is never cleared, so a workspace back on Free still points at its canceled subscription.
const cancelSubscriptionIfLive = async (subscriptionId: string) => {
  const s = stripe();
  const subscription = await s.subscriptions.retrieve(subscriptionId);
  if (subscription.status !== "canceled" && subscription.status !== "incomplete_expired") {
    await s.subscriptions.cancel(subscriptionId);
  }
};

export const getWorkspace = async (input: z.infer<typeof GetWorkspaceSchema>): Promise<Workspace> => {
  const { workspaceId } = GetWorkspaceSchema.parse(input);

  const workspace = await db
    .select({
      id: workspaces.id,
      name: workspaces.name,
      tierName: subscriptionTiers.name,
      settings: workspaces.settings,
    })
    .from(workspaces)
    .innerJoin(subscriptionTiers, eq(workspaces.tierId, subscriptionTiers.id))
    .where(eq(workspaces.id, workspaceId))
    .limit(1);

  if (workspace.length === 0) {
    throw new Error("Workspace not found");
  }

  let addons: string[] = [];

  if (isFeatureEnabled(Feature.SUBSCRIPTION)) {
    const addonDefinitions = await db
      .select({ addonSlug: workspaceAddons.addonSlug })
      .from(workspaceAddons)
      .where(eq(workspaceAddons.workspaceId, workspaceId));

    addons = addonDefinitions.map((a) => a.addonSlug);
  }

  return {
    id: workspace[0].id,
    name: workspace[0].name,
    tierName: workspace[0].tierName as WorkspaceTier,
    addons,
    privacyMode: resolvePrivacyMode(parseWorkspaceSettings(workspace[0].settings), workspace[0].tierName),
  };
};

export const getWorkspaceUsers = async (input: z.infer<typeof GetWorkspaceUsersSchema>): Promise<WorkspaceUser[]> => {
  const { workspaceId } = GetWorkspaceUsersSchema.parse(input);

  const workspaceUsers = (await db
    .select({
      id: users.id,
      name: users.name,
      email: users.email,
      role: membersOfWorkspaces.memberRole,
      createdAt: membersOfWorkspaces.createdAt,
    })
    .from(users)
    .innerJoin(membersOfWorkspaces, eq(users.id, membersOfWorkspaces.userId))
    .where(eq(membersOfWorkspaces.workspaceId, workspaceId))) as WorkspaceUser[];

  return workspaceUsers;
};

export const getWorkspaceInfo = async (workspaceId: string): Promise<Workspace> => {
  const [workspace] = await db
    .select({
      id: workspaces.id,
      name: workspaces.name,
      tierName: subscriptionTiers.name,
    })
    .from(workspaces)
    .innerJoin(subscriptionTiers, eq(workspaces.tierId, subscriptionTiers.id))
    .where(eq(workspaces.id, workspaceId))
    .limit(1);

  let addons: string[] = [];

  if (isFeatureEnabled(Feature.SUBSCRIPTION)) {
    const addonDefinitions = await db
      .select({ addonSlug: workspaceAddons.addonSlug })
      .from(workspaceAddons)
      .where(eq(workspaceAddons.workspaceId, workspaceId));

    addons = addonDefinitions.map((a) => a.addonSlug);
  }

  return {
    ...workspace,
    tierName: workspace.tierName as WorkspaceTier,
    addons,
  };
};

export { getWorkspaceUsage } from "./usage-summary";

export const updateRole = async (input: z.infer<typeof UpdateRoleSchema>) => {
  const { workspaceId, userId, role } = UpdateRoleSchema.parse(input);
  assertMembershipNotSsoManaged();

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  const [targetUser] = await db
    .select({ memberRole: membersOfWorkspaces.memberRole })
    .from(membersOfWorkspaces)
    .where(and(eq(membersOfWorkspaces.workspaceId, workspaceId), eq(membersOfWorkspaces.userId, userId)));

  if (!targetUser) {
    throw new Error("User not found in workspace");
  }

  if (targetUser.memberRole === "owner") {
    throw new Error("Cannot change owner role");
  }

  await db
    .update(membersOfWorkspaces)
    .set({ memberRole: role })
    .where(and(eq(membersOfWorkspaces.workspaceId, workspaceId), eq(membersOfWorkspaces.userId, userId)));

  await cache.remove(MEMBER_ROLE_CACHE_KEY(workspaceId, userId)).catch((e) => {
    console.error("Error clearing member role cache after role update", e);
  });

  return { success: true, message: "User role updated successfully" };
};

type Transaction = Parameters<Parameters<typeof db.transaction>[0]>[0];

// Locks the workspace's owner rows plus `userId`'s row. Removal and transfer both take this lock, so
// concurrent calls serialize and each re-checks roles that are current when it commits.
const lockOwnersAndMember = (tx: Transaction, workspaceId: string, userId: string) =>
  tx
    .select({ userId: membersOfWorkspaces.userId, memberRole: membersOfWorkspaces.memberRole })
    .from(membersOfWorkspaces)
    .where(
      and(
        eq(membersOfWorkspaces.workspaceId, workspaceId),
        or(eq(membersOfWorkspaces.memberRole, "owner"), eq(membersOfWorkspaces.userId, userId))
      )
    )
    .for("update");

export const TransferOwnershipSchema = z.object({
  workspaceId: z.guid(),
  // Compared against ids read back from Postgres, which are lowercase.
  newOwnerId: z.guid().transform((id) => id.toLowerCase()),
});

export async function transferOwnership(input: z.infer<typeof TransferOwnershipSchema>) {
  const { workspaceId, newOwnerId } = TransferOwnershipSchema.parse(input);
  assertMembershipNotSsoManaged();

  const session = await getServerSession();
  if (!session?.user?.id) {
    throw new AuthorizationError("Unauthorized: User not authenticated", 401);
  }
  const currentOwnerId = session.user.id;

  await checkUserWorkspaceRole({ workspaceId, roles: ["owner"] });

  await db.transaction(async (tx) => {
    const rows = await lockOwnersAndMember(tx, workspaceId, newOwnerId);

    if (!rows.some((row) => row.userId === currentOwnerId && row.memberRole === "owner")) {
      throw new AuthorizationError("Only the workspace owner can transfer ownership", 403);
    }
    const newOwner = rows.find((row) => row.userId === newOwnerId);
    if (!newOwner) {
      throw new NotFoundError("New owner not found in workspace");
    }
    if (newOwner.memberRole !== "admin") {
      throw new ApiError("New owner must be an admin", 400);
    }

    await tx
      .update(membersOfWorkspaces)
      .set({ memberRole: "admin" })
      .where(and(eq(membersOfWorkspaces.userId, currentOwnerId), eq(membersOfWorkspaces.workspaceId, workspaceId)));

    await tx
      .update(membersOfWorkspaces)
      .set({ memberRole: "owner" })
      .where(and(eq(membersOfWorkspaces.userId, newOwnerId), eq(membersOfWorkspaces.workspaceId, workspaceId)));
  });

  await Promise.all(
    [currentOwnerId, newOwnerId].map((id) => cache.remove(MEMBER_ROLE_CACHE_KEY(workspaceId, id)))
  ).catch((e) => {
    console.error("Error clearing member role cache after ownership transfer", e);
  });
  // A trial-locked workspace admits only its owner, so cached access flips for both users.
  await invalidateMemberAccessCache(workspaceId, [currentOwnerId, newOwnerId]);

  return { success: true };
}

export async function removeUserFromWorkspace(input: z.infer<typeof RemoveUserSchema>) {
  const { workspaceId, userId } = RemoveUserSchema.parse(input);
  assertMembershipNotSsoManaged();

  const session = await getServerSession();
  if (!session?.user?.id) {
    throw new Error("Unauthorized: User not authenticated");
  }

  const authenticatedUserId = session.user.id;

  const callerRole =
    authenticatedUserId === userId ? null : await checkUserWorkspaceRole({ workspaceId, roles: ["owner", "admin"] });

  await db.transaction(async (tx) => {
    const rows = await lockOwnersAndMember(tx, workspaceId, userId);

    const target = rows.find((row) => row.userId === userId);
    if (!target) {
      throw new NotFoundError("User not found in workspace");
    }
    if (target.memberRole === "owner") {
      if (callerRole === "admin") {
        throw new AuthorizationError("Only an owner can remove another owner", 403);
      }
      if (!rows.some((row) => row.memberRole === "owner" && row.userId !== userId)) {
        throw new AuthorizationError("A workspace must keep an owner. Transfer ownership first.", 403);
      }
    }

    await tx
      .delete(membersOfWorkspaces)
      .where(and(eq(membersOfWorkspaces.workspaceId, workspaceId), eq(membersOfWorkspaces.userId, userId)));
    await unsubscribeMemberFromWorkspaceNotifications(tx, workspaceId, userId);
  });

  try {
    await cache.remove(MEMBER_ROLE_CACHE_KEY(workspaceId, userId));
  } catch (e) {
    console.error("Error clearing cache after user removal", e);
  }
  await invalidateMemberAccessCache(workspaceId, [userId]);

  return { success: true };
}

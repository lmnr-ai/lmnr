import { and, eq } from "drizzle-orm";
import { type Metadata } from "next";
import { notFound } from "next/navigation";

import SharedSettings from "@/components/shared-settings";
import { getSubscriptionDetails, getUpcomingInvoice } from "@/lib/actions/checkout";
import { getActiveTrial, isStarterTrialEligible } from "@/lib/actions/checkout/trial";
import { getProjectDetails } from "@/lib/actions/project";
import { getApiKeys } from "@/lib/actions/project-api-keys";
import { workspaceHasAuditLog } from "@/lib/actions/usage/plan-gates";
import { getWorkspaceStats } from "@/lib/actions/usage/workspace-stats";
import { getWorkspace } from "@/lib/actions/workspace";
import { requireProjectAccess } from "@/lib/authorization";
import { db } from "@/lib/db/drizzle";
import { membersOfWorkspaces, workspaceInvitations } from "@/lib/db/migrations/schema";
import { Feature, isFeatureEnabled } from "@/lib/features/features";
import { getBrokerLicenseKey, getLicenseStatus } from "@/lib/license";

export const metadata: Metadata = {
  title: "Settings",
};

// Settings renders INSIDE the project layout (so the project sidebar stays visible) and implicitly
// targets this project + its workspace — there are no pickers; section is chosen via ?tab=.
export default async function ProjectSettingsPage(props: { params: Promise<{ projectId: string }> }) {
  const params = await props.params;

  // Redirects to /sign-in / notFound() itself.
  const session = await requireProjectAccess(params.projectId);
  const user = session.user;

  const projectDetails = await getProjectDetails(params.projectId);
  const workspaceId = projectDetails.workspaceId;

  const [workspace, apiKeys, license, brokerLicenseKey, auditLogAvailable] = await Promise.all([
    getWorkspace({ workspaceId }),
    getApiKeys({ projectId: params.projectId }),
    getLicenseStatus(),
    process.env.SLACK_BROKER_URL ? getBrokerLicenseKey() : null,
    workspaceHasAuditLog(workspaceId),
  ]);

  const userMembership = await db
    .select({ role: membersOfWorkspaces.memberRole })
    .from(membersOfWorkspaces)
    .where(and(eq(membersOfWorkspaces.userId, user.id), eq(membersOfWorkspaces.workspaceId, workspaceId)))
    .limit(1)
    .then((res) => res[0]);

  if (!userMembership) {
    return notFound();
  }

  const isOwner = userMembership.role === "owner";
  const currentUserRole = userMembership.role || "member";

  const workspaceStats = await getWorkspaceStats(workspaceId).catch((e) => {
    console.error("Error fetching workspace stats:", e);
    return null;
  });

  // Invitations carry invitee emails, so only roles that can manage them receive them.
  const canManageInvitations = currentUserRole === "owner" || currentUserRole === "admin";
  const invitations = canManageInvitations
    ? await db.query.workspaceInvitations
        .findMany({
          where: eq(workspaceInvitations.workspaceId, workspaceId),
        })
        .catch((e) => {
          console.error("Error fetching invitations:", e);
          return [];
        })
    : [];

  const canManageBilling = isFeatureEnabled(Feature.SUBSCRIPTION) && ["owner", "admin"].includes(currentUserRole);

  const isPaidTier = workspace.tierName !== "Free";
  let subscription = null;
  let upcomingInvoice = null;

  const trialEligible =
    canManageBilling &&
    currentUserRole === "owner" &&
    !isPaidTier &&
    (await isStarterTrialEligible(workspaceId, user.id));

  if (canManageBilling && isPaidTier) {
    try {
      [subscription, upcomingInvoice] = await Promise.all([
        getSubscriptionDetails(workspaceId),
        getUpcomingInvoice(workspaceId),
      ]);
    } catch (error) {
      console.error("Error fetching subscription details:", error);
    }
  }

  const activeTrial = isPaidTier ? await getActiveTrial(workspaceId) : undefined;
  const trial = activeTrial
    ? {
        endsAt: activeTrial.endsAt,
        convertsToPaid: !!subscription?.hasPaymentMethod && !subscription.cancelAtPeriodEnd,
      }
    : null;

  return (
    <SharedSettings
      workspace={workspace}
      projectId={params.projectId}
      apiKeys={apiKeys}
      invitations={invitations}
      workspaceStats={workspaceStats}
      isOwner={isOwner}
      currentUserRole={currentUserRole}
      subscription={subscription}
      upcomingInvoice={upcomingInvoice}
      canManageBilling={canManageBilling}
      trialEligible={trialEligible}
      trial={trial}
      slackClientId={process.env.SLACK_CLIENT_ID}
      slackRedirectUri={process.env.SLACK_REDIRECT_URL}
      slackBrokerEnabled={!!brokerLicenseKey}
      license={license}
      auditLogAvailable={auditLogAvailable}
    />
  );
}

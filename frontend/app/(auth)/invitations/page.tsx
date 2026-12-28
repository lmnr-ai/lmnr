import { differenceInMinutes } from "date-fns";
import { and, eq } from "drizzle-orm";
import jwt, { type JwtPayload } from "jsonwebtoken";
import { revalidatePath } from "next/cache";
import Link from "next/link";
import { notFound, redirect } from "next/navigation";

import InvitationActions from "@/components/invitations/invitation-actions";
import WrongAccountActions from "@/components/invitations/wrong-account-actions";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { clearOnboardingState } from "@/lib/actions/onboarding";
import { getNewestProjectId } from "@/lib/actions/projects";
import { subscribeMemberToWorkspaceNotifications } from "@/lib/actions/workspaces/subscribe";
import { recordAuditEvent } from "@/lib/audit";
import { getServerSession } from "@/lib/auth-session";
import { invalidateMemberAccessCache } from "@/lib/authorization";
import { db } from "@/lib/db/drizzle";
import { membersOfWorkspaces, workspaceInvitations, workspaces } from "@/lib/db/migrations/schema";
import { Feature, isFeatureEnabled } from "@/lib/features/features";
import { SSO_MANAGED_MEMBERSHIP_MESSAGE } from "@/lib/workspaces/types";

const INVITATION_EXPIRY_MINUTES = 10080; // 7 days

const verifyToken = (token: string): JwtPayload => {
  try {
    return jwt.verify(token, (process.env.BETTER_AUTH_SECRET ?? process.env.NEXTAUTH_SECRET)!) as JwtPayload;
  } catch (error) {
    console.error("Token verification failed:", token);
    notFound();
  }
};

// Not a server action itself: the page's two actions call it with the id from the verified token.
const handleInvitation = async (action: "accept" | "decline", id: string) => {
  if (id) {
    // Re-derive the actor from the live session here — this is the
    // authorization boundary, so don't trust an id bound at render time.
    const session = await getServerSession();
    if (!session?.user) {
      return redirect("/sign-in");
    }
    const userId = session.user.id;

    const invitation = await db.query.workspaceInvitations.findFirst({
      where: eq(workspaceInvitations.id, id),
    });

    if (!invitation) {
      throw new Error("No invitation found.");
    }
    const { workspaceId } = invitation;

    // The invite link is shareable, so possessing it is NOT consent: only the invited
    // email may act on it. Legacy rows with no stored email can't be enforced.
    if (invitation.email && invitation.email.toLowerCase() !== session.user.email.toLowerCase()) {
      throw new Error("This invitation was sent to a different email address.");
    }

    if (action === "accept") {
      if (isFeatureEnabled(Feature.SSO_MANAGED_MEMBERSHIP)) {
        throw new Error(SSO_MANAGED_MEMBERSHIP_MESSAGE);
      }
      await db.transaction(async (tx) => {
        await tx
          .delete(workspaceInvitations)
          .where(and(eq(workspaceInvitations.id, id), eq(workspaceInvitations.workspaceId, workspaceId)));

        // Idempotent: re-accepting (or accepting while already a member) shouldn't 500.
        await tx
          .insert(membersOfWorkspaces)
          .values({ userId, memberRole: "member", workspaceId })
          .onConflictDoNothing();
      });

      // A project link opened before joining cached "not a member"; clear it before the redirect below.
      await invalidateMemberAccessCache(workspaceId, [userId]);

      await recordAuditEvent({
        resource: "member",
        action: "join",
        userId,
        workspaceId,
        resourceId: userId,
        resourceLabel: session.user.email,
      });

      // Best-effort: a subscribe failure must not skip the onboarding cleanup +
      // redirect below, or the (app) layout would trap the now-member in the wizard.
      try {
        await subscribeMemberToWorkspaceNotifications(workspaceId, session.user.email);
      } catch (e) {
        console.error("Failed to subscribe member to workspace notifications:", e);
      }

      // Joining a real team workspace supersedes any in-progress wizard — without
      // this clear, the (app) layout would bounce back to /onboarding.
      await clearOnboardingState();

      // Land in the joined workspace's newest project; /projects (its own resolver) if it has none.
      const joinedProjectId = await getNewestProjectId(workspaceId);
      revalidatePath("/projects");
      redirect(joinedProjectId ? `/project/${joinedProjectId}/traces` : "/projects");
    }

    if (action === "decline") {
      await db
        .delete(workspaceInvitations)
        .where(and(eq(workspaceInvitations.id, id), eq(workspaceInvitations.workspaceId, workspaceId)));

      revalidatePath("/projects");
      redirect("/projects");
    }
  }
};

export default async function InvitationsPage(props: {
  params: Promise<Record<string, never>>;
  searchParams?: Promise<{ [key: string]: string | string[] | undefined }>;
}) {
  const searchParams = await props.searchParams;
  const token = searchParams?.token as string;

  if (!token) {
    return notFound();
  }

  // Encode when embedding: an unescaped `?token=` would be parsed as a param of
  // the auth page itself, so the user would come back here without the token.
  const invitationUrl = `/invitations?token=${encodeURIComponent(token)}`;

  const session = await getServerSession();
  const user = session?.user;

  if (!user) {
    return redirect(`/sign-up?callbackUrl=${encodeURIComponent(invitationUrl)}`);
  }

  const decoded = verifyToken(token);

  const workspace = await db.query.workspaces.findFirst({
    where: eq(workspaces.id, decoded.workspaceId),
  });

  if (!workspace) {
    return notFound();
  }

  const invitation = await db.query.workspaceInvitations.findFirst({
    where: eq(workspaceInvitations.id, decoded.id),
  });

  const isExpired =
    !invitation || differenceInMinutes(new Date(), new Date(invitation?.createdAt)) > INVITATION_EXPIRY_MINUTES;

  const isWrongAccount = !!invitation?.email && invitation.email.toLowerCase() !== user.email.toLowerCase();

  async function acceptInvitation() {
    "use server";
    return handleInvitation("accept", decoded.id);
  }

  async function declineInvitation() {
    "use server";
    return handleInvitation("decline", decoded.id);
  }

  return (
    <div className="flex-1 flex items-center justify-center bg-background p-6">
      {isExpired ? (
        <Card className="w-full max-w-md">
          <CardHeader>
            <CardTitle>Invitation expired</CardTitle>
            <CardDescription>
              This invitation is no longer valid. Ask a workspace admin to send a new one.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <Button asChild variant="outline" className="w-full mt-2">
              <Link href="/projects">Go to home</Link>
            </Button>
          </CardContent>
        </Card>
      ) : isWrongAccount ? (
        <Card className="w-full max-w-md">
          <CardHeader>
            <span className="text-xs text-muted-foreground/80">Signed in as {user.email}</span>
            <CardTitle>Wrong account</CardTitle>
            <CardDescription className="mt-1">
              This invitation was sent to a different email address. Sign out and sign back in with the invited account
              to accept it.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <WrongAccountActions workspaceId={decoded.workspaceId} invitationUrl={invitationUrl} />
          </CardContent>
        </Card>
      ) : (
        <Card className="w-full max-w-md">
          <CardHeader>
            <span className="text-xs text-muted-foreground/80">Signed in as {user.email}</span>
            <CardTitle>Join {workspace.name}</CardTitle>
            <CardDescription className="mt-1">
              You&apos;ve been invited to collaborate on this workspace on Laminar.
            </CardDescription>
          </CardHeader>
          <CardContent>
            <InvitationActions
              workspaceId={decoded.workspaceId}
              acceptInvitation={acceptInvitation}
              declineInvitation={declineInvitation}
            />
          </CardContent>
        </Card>
      )}
    </div>
  );
}

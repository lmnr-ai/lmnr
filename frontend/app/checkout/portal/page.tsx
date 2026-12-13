import { type Metadata } from "next";
import { redirect } from "next/navigation";
import { z } from "zod/v4";

import { getPaymentMethodPortalUrl } from "@/lib/actions/checkout";
import { getWorkspaceSettingsPath } from "@/lib/actions/projects";
import { recordAuditEvent } from "@/lib/audit";
import { getServerSession } from "@/lib/auth-session";
import { getWorkspaceRole } from "@/lib/authorization";

export const metadata: Metadata = {
  title: "Billing portal - Laminar",
  description: "Redirecting to your Stripe billing portal.",
};

export default async function CheckoutPortalPage(props: {
  searchParams?: Promise<{ [key: string]: string | string[] | undefined }>;
}) {
  const searchParams = await props.searchParams;
  const parsedWorkspaceId = z.guid().safeParse(searchParams?.workspaceId);
  if (!parsedWorkspaceId.success) {
    redirect("/projects");
  }
  const workspaceId = parsedWorkspaceId.data;

  const session = await getServerSession();
  if (!session) {
    const callback = `/checkout/portal?workspaceId=${encodeURIComponent(workspaceId)}`;
    redirect(`/sign-in?callbackUrl=${encodeURIComponent(callback)}`);
  }

  // The billing path carries the workspace's newest project id, so only members may see it.
  if (!(await getWorkspaceRole(workspaceId, session.user.id))) {
    redirect("/projects");
  }

  const workspaceBillingUrl = await getWorkspaceSettingsPath(workspaceId, "billing");

  let portalUrl: string;
  try {
    portalUrl = await getPaymentMethodPortalUrl({
      workspaceId,
      returnUrl: `${process.env.NEXT_PUBLIC_URL ?? "https://lmnr.ai"}${workspaceBillingUrl}`,
    });
  } catch (e) {
    console.error("Failed to open billing portal from email link", e);
    redirect(workspaceBillingUrl);
  }

  await recordAuditEvent({ resource: "subscription", action: "view", workspaceId });
  redirect(portalUrl);
}

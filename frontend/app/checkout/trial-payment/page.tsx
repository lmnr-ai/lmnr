import { type Metadata } from "next";
import { redirect } from "next/navigation";
import { z } from "zod/v4";

import { getTrialPaymentUrl } from "@/lib/actions/checkout/trial";
import { getWorkspaceSettingsPath } from "@/lib/actions/projects";
import { getServerSession } from "@/lib/auth-session";
import { getWorkspaceRole } from "@/lib/authorization";

export const metadata: Metadata = {
  title: "Add payment method - Laminar",
  description: "Redirecting to Stripe to add a payment method.",
};

// Trial email CTA: opens Stripe setup Checkout while the trial runs; otherwise (trial over,
// or not an owner/admin) falls back to the workspace billing tab.
export default async function TrialPaymentPage(props: {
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
    const callback = `/checkout/trial-payment?workspaceId=${encodeURIComponent(workspaceId)}`;
    redirect(`/sign-in?callbackUrl=${encodeURIComponent(callback)}`);
  }

  // The billing path carries the workspace's newest project id, so only members may see it.
  if (!(await getWorkspaceRole(workspaceId, session.user.id))) {
    redirect("/projects");
  }

  const workspaceBillingUrl = await getWorkspaceSettingsPath(workspaceId, "billing");

  let checkoutUrl: string;
  try {
    checkoutUrl = await getTrialPaymentUrl({
      workspaceId,
      returnUrl: `${process.env.NEXT_PUBLIC_URL ?? "https://lmnr.ai"}${workspaceBillingUrl}`,
    });
  } catch {
    redirect(workspaceBillingUrl);
  }

  redirect(checkoutUrl);
}

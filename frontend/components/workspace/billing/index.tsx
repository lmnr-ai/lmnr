"use client";

import { Calendar, ExternalLink, Info, Loader2 } from "lucide-react";
import Link from "next/link";
import { useEffect, useState } from "react";

import RoleLocked from "@/components/settings/role-lock";
import { SettingsSection, SettingsSectionHeader } from "@/components/settings/settings-section";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import WorkspaceAddons from "@/components/workspace/billing/addons";
import CancelSubscriptionDialog from "@/components/workspace/billing/cancel-subscription-dialog";
import StartTrialButton from "@/components/workspace/billing/start-trial-button";
import SwitchTierDialog from "@/components/workspace/billing/switch-tier-dialog";
import TrialActions from "@/components/workspace/billing/trial-actions";
import {
  formatCurrency,
  formatDate,
  formatShortDate,
  groupLinesByPeriod,
  type TierKey,
  TIERS,
} from "@/components/workspace/billing/utils";
import {
  LOOKUP_KEY_DISPLAY_NAMES,
  type PaidTier,
  type SubscriptionDetails,
  TIER_CONFIG,
  type UpcomingInvoiceInfo,
} from "@/lib/actions/checkout/types";
import { track } from "@/lib/posthog";
import { cn } from "@/lib/utils";
import { type Workspace } from "@/lib/workspaces/types";

interface WorkspaceBillingProps {
  workspace: Workspace;
  isOwner: boolean;
  canManageBilling: boolean;
  subscription: SubscriptionDetails | null;
  upcomingInvoice: UpcomingInvoiceInfo | null;
  trialEligible: boolean;
}

function UpcomingInvoiceCard({ upcomingInvoice }: { upcomingInvoice: UpcomingInvoiceInfo }) {
  const groups = groupLinesByPeriod(upcomingInvoice.lines);
  const subtotal = upcomingInvoice.lines.reduce((sum, l) => sum + l.amount, 0);
  const appliedCredit =
    upcomingInvoice.startingBalance < 0
      ? Math.min(Math.abs(upcomingInvoice.startingBalance), Math.max(subtotal, 0))
      : 0;

  return (
    <Card className="border-0">
      <CardHeader className="pb-3">
        <div className="flex items-center justify-between">
          <CardTitle className="text-base">Upcoming invoice</CardTitle>
          <Tooltip>
            <TooltipTrigger asChild>
              <span className="text-xs px-2 py-0.5 rounded bg-secondary text-muted-foreground font-medium flex items-center gap-1 cursor-help">
                <Info className="h-3 w-3" />
                Estimated
              </span>
            </TooltipTrigger>
            <TooltipContent side="top" className="max-w-[200px] text-center">
              <p>This is an estimate. The final amount may change based on your usage.</p>
            </TooltipContent>
          </Tooltip>
        </div>
        <CardDescription className="text-xs">Due {formatDate(upcomingInvoice.periodStart)}</CardDescription>
      </CardHeader>
      <CardContent>
        <div className="border rounded-md overflow-hidden text-sm">
          {groups.map((group, gi) => (
            <div key={group.key} className={cn(gi > 0 && "border-t")}>
              <Tooltip>
                <TooltipTrigger asChild>
                  <div className="flex items-center gap-1.5 px-3 pt-2 pb-1.5 bg-secondary/40 text-[11px] font-medium text-muted-foreground cursor-default w-fit">
                    <Calendar className="h-3 w-3 shrink-0 mb-0.5" />
                    {formatShortDate(group.periodStart)} – {formatShortDate(group.periodEnd)}
                  </div>
                </TooltipTrigger>
                <TooltipContent side="top" align="start" className="bg-background">
                  {formatDate(group.periodStart)} – {formatDate(group.periodEnd)}
                </TooltipContent>
              </Tooltip>
              <div>
                {group.lines.map((line, i) => {
                  const displayName = line.lookupKey
                    ? (LOOKUP_KEY_DISPLAY_NAMES[line.lookupKey] ?? line.lookupKey)
                    : "Other";
                  return (
                    <div
                      key={i}
                      className="flex justify-between items-center px-3 py-1.5 font-mono text-xs text-secondary-foreground"
                    >
                      <span className="truncate mr-2">{displayName}</span>
                      <span className="shrink-0">{formatCurrency(line.amount, upcomingInvoice.currency)}</span>
                    </div>
                  );
                })}
              </div>
            </div>
          ))}
          {appliedCredit > 0 && (
            <Tooltip>
              <TooltipTrigger asChild>
                <div className="flex justify-between items-center px-3 py-1.5 border-t text-xs cursor-help">
                  <span className="text-emerald-500 font-medium flex items-center gap-1">
                    <Info className="h-3 w-3" />
                    Applied credit
                  </span>
                  <span className="font-mono text-emerald-500">
                    −{formatCurrency(appliedCredit, upcomingInvoice.currency)}
                  </span>
                </div>
              </TooltipTrigger>
              <TooltipContent side="top" align="start" className="bg-background max-w-60">
                <p>Credit from prorated refund of your previous plan, applied to this invoice.</p>
              </TooltipContent>
            </Tooltip>
          )}
          <div className="flex justify-between items-center px-3 py-2 font-semibold border-t bg-secondary/30">
            <span>Total</span>
            <span className="font-mono">{formatCurrency(upcomingInvoice.amountDue, upcomingInvoice.currency)}</span>
          </div>
        </div>
      </CardContent>
    </Card>
  );
}

export default function WorkspaceBilling({
  workspace,
  isOwner,
  canManageBilling,
  subscription,
  upcomingInvoice,
  trialEligible,
}: WorkspaceBillingProps) {
  const [isLoadingPortal, setIsLoadingPortal] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // DB rows may carry the "Starter" display name for the internal "hobby" tier.
  const workspaceTierKey = workspace.tierName.toLowerCase() === "starter" ? "hobby" : workspace.tierName.toLowerCase();
  const currentTierKey: TierKey = subscription ? (subscription.currentTier as TierKey) : (workspaceTierKey as TierKey);
  const currentTierInfo = TIERS.find((t) => t.key === currentTierKey)?.info;
  const isFree = currentTierKey === "free";

  useEffect(() => {
    track("billing", "page_viewed", { tier: currentTierKey });
  }, []);

  const handleManagePaymentMethods = async () => {
    setIsLoadingPortal(true);
    try {
      const returnUrl = window.location.href;
      const res = await fetch(`/api/workspaces/${workspace.id}/subscription/payment-portal`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ returnUrl }),
      });
      if (!res.ok) {
        const err = await res.json();
        throw new Error(err.error ?? "Failed to open payment methods");
      }
      const { url } = (await res.json()) as { url: string };
      window.open(url, "_blank", "noopener,noreferrer");
    } catch (e: any) {
      setError(e.message ?? "Failed to open payment methods");
    } finally {
      setIsLoadingPortal(false);
    }
  };

  const getActionForTier = (tierKey: TierKey): "current" | "upgrade" | "downgrade" | "contact" => {
    if (tierKey === currentTierKey) return "current";
    if (tierKey === "enterprise") return "contact";

    const tierOrder = ["free", "hobby", "pro"];
    const currentIndex = tierOrder.indexOf(currentTierKey);
    const targetIndex = tierOrder.indexOf(tierKey);

    if (currentIndex === -1 || targetIndex === -1) return "contact";
    return targetIndex > currentIndex ? "upgrade" : "downgrade";
  };

  const renderTierAction = (tierKey: TierKey) => {
    const action = getActionForTier(tierKey);

    if (action === "current") {
      return (
        <Button variant="secondary" className="w-full h-8 text-xs" disabled>
          Current
        </Button>
      );
    }

    if (tierKey === "free") return null;

    if (tierKey === "enterprise") {
      return (
        <Link
          href="mailto:founders@lmnr.ai?subject=Enterprise%20Inquiry"
          className="block"
          onClick={() => track("billing", "contact_us_clicked")}
        >
          <Button variant="outline" className="w-full h-8 text-xs bg-transparent">
            Contact us
          </Button>
        </Link>
      );
    }

    const label = action === "upgrade" ? "Upgrade" : "Downgrade";

    if (!canManageBilling || subscription?.cancelAtPeriodEnd) {
      return (
        <RoleLocked lock={canManageBilling ? null : "admin"} className="flex w-full">
          <Button variant="secondary" className="w-full h-8 text-xs" disabled>
            {label}
          </Button>
        </RoleLocked>
      );
    }

    if (isFree && tierKey === "hobby" && trialEligible) {
      return (
        <div className="flex flex-col gap-1.5">
          <StartTrialButton workspaceId={workspace.id} onError={setError} />
          <Link
            href={`/checkout?lookupKey=${TIER_CONFIG.hobby.lookupKey}&workspaceId=${workspace.id}`}
            className="text-xs text-center text-muted-foreground hover:text-foreground"
            onClick={() => track("billing", "upgrade_clicked", { from_tier: currentTierKey, to_tier: tierKey })}
          >
            or subscribe now
          </Link>
        </div>
      );
    }

    if (isFree) {
      return (
        <Link
          href={`/checkout?lookupKey=${TIER_CONFIG[tierKey as PaidTier].lookupKey}&workspaceId=${workspace.id}`}
          className="block"
          onClick={() => track("billing", "upgrade_clicked", { from_tier: currentTierKey, to_tier: tierKey })}
        >
          <Button variant={tierKey === "pro" ? "default" : "outline"} className="w-full h-8 text-xs">
            Upgrade
          </Button>
        </Link>
      );
    }

    const targetTierInfo = TIERS.find((t) => t.key === tierKey)?.info;
    return (
      <SwitchTierDialog
        workspaceId={workspace.id}
        fromTier={currentTierKey as PaidTier}
        targetTier={tierKey as PaidTier}
        action={action as "upgrade" | "downgrade"}
        currentTierName={currentTierInfo?.name ?? workspace.tierName}
        targetTierName={targetTierInfo?.name ?? tierKey}
        targetTierPrice={targetTierInfo?.price ?? ""}
        targetTierPriceSubtext={targetTierInfo?.priceSubtext ?? ""}
        needsPaymentMethod={!!subscription?.trialEnd && !subscription.hasPaymentMethod}
        onError={setError}
      >
        <Button variant={action === "upgrade" ? "default" : "outline"} className="w-full h-8 text-xs">
          {label}
        </Button>
      </SwitchTierDialog>
    );
  };

  return (
    <>
      <SettingsSectionHeader title="Billing" description="Manage your workspace plan and billing" />

      {error && (
        <div className="bg-destructive/10 border border-destructive-border/20 text-destructive-text rounded-md p-3 text-sm">
          {error}
        </div>
      )}

      {canManageBilling && subscription && (
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4 max-w-4xl">
          <Card className="border-0">
            <CardHeader className="pb-3">
              <div className="flex items-center justify-between">
                <CardTitle className="text-base">Current plan</CardTitle>
                <span
                  className={cn(
                    "text-xs px-2 py-0.5 rounded-md font-medium",
                    subscription.cancelAtPeriodEnd || subscription.trialEnd
                      ? "bg-yellow-500/10 text-yellow-500"
                      : "bg-primary/10 text-primary-text"
                  )}
                >
                  {subscription.trialEnd
                    ? "Free trial"
                    : subscription.cancelAtPeriodEnd
                      ? "Cancels at period end"
                      : subscription.status}
                </span>
              </div>
            </CardHeader>
            <CardContent className="flex flex-col gap-3">
              <div className="flex items-baseline gap-2">
                <span className="text-2xl font-bold">{currentTierInfo?.name ?? workspace.tierName}</span>
                <span className="text-muted-foreground">
                  {currentTierInfo?.price}
                  {currentTierInfo?.priceSubtext && ` ${currentTierInfo.priceSubtext}`}
                </span>
              </div>
              <div className="text-sm text-secondary-foreground">
                {formatDate(subscription.currentPeriodStart)} – {formatDate(subscription.currentPeriodEnd)}
              </div>
              {subscription.cancelAtPeriodEnd && !subscription.trialEnd && (
                <p className="text-sm text-yellow-500">Access until {formatDate(subscription.currentPeriodEnd)}</p>
              )}
              {subscription.trialEnd && (
                <TrialActions
                  workspaceId={workspace.id}
                  trialEnd={subscription.trialEnd}
                  hasPaymentMethod={subscription.hasPaymentMethod}
                  cancelAtPeriodEnd={subscription.cancelAtPeriodEnd}
                  onError={setError}
                />
              )}
              {!subscription.cancelAtPeriodEnd && !subscription.trialEnd && !isOwner && (
                <div className="pt-2">
                  <RoleLocked lock="owner">
                    <div className="flex gap-2">
                      <Button className="bg-secondary" variant="outline" disabled>
                        Billing portal
                        <ExternalLink className="h-3 w-3 ml-1.5" />
                      </Button>
                      <Button variant="outline" className="text-destructive-text border-destructive-border" disabled>
                        Cancel plan
                      </Button>
                    </div>
                  </RoleLocked>
                </div>
              )}
              {!subscription.cancelAtPeriodEnd && !subscription.trialEnd && isOwner && (
                <div className="pt-2 flex gap-2">
                  <Button
                    className="bg-secondary"
                    variant="outline"
                    onClick={handleManagePaymentMethods}
                    disabled={isLoadingPortal}
                  >
                    {isLoadingPortal && <Loader2 className="animate-spin h-3.5 w-3.5 mr-1.5" />}
                    Billing portal
                    <ExternalLink className="h-3 w-3 ml-1.5" />
                  </Button>
                  <CancelSubscriptionDialog
                    workspaceId={workspace.id}
                    tierName={currentTierInfo?.name ?? workspace.tierName}
                    periodEnd={formatDate(subscription.currentPeriodEnd)}
                    onError={setError}
                  >
                    <Button
                      variant="outline"
                      className="text-destructive-text border-destructive-border hover:bg-destructive/10"
                    >
                      Cancel plan
                    </Button>
                  </CancelSubscriptionDialog>
                </div>
              )}
            </CardContent>
          </Card>

          {upcomingInvoice && <UpcomingInvoiceCard upcomingInvoice={upcomingInvoice} />}
        </div>
      )}

      <SettingsSection>
        <SettingsSectionHeader size="sm" title="Plans" description="Compare and switch between available plans" />
        <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2">
          {TIERS.map(({ key, info }, i) => {
            const isCurrent = getActionForTier(key) === "current";

            return (
              <div
                key={key}
                className={cn(
                  "p-4 rounded-lg bg-surface-300 flex flex-col justify-between min-h-[180px]",
                  isCurrent && "ring-1 ring-primary/50",
                  key === "pro" && !isCurrent && "border-primary/50"
                )}
              >
                <div className="flex flex-col gap-4">
                  <div>
                    <div className="flex items-center gap-2">
                      <h3 className="font-semibold text-sm">{info.name}</h3>
                      {isCurrent && (
                        <span className="text-[10px] px-1.5 py-0.5 rounded-full bg-primary text-primary-foreground font-medium">
                          Current
                        </span>
                      )}
                    </div>
                    <div className="flex items-baseline gap-1 mt-1">
                      <span className="text-xl font-bold">{info.price}</span>
                      {info.priceSubtext && <span className="text-xs text-muted-foreground">{info.priceSubtext}</span>}
                    </div>
                  </div>

                  <div className="flex flex-col gap-1.5">
                    {info.features.map((feature, index) => (
                      <div key={index} className="text-sm text-secondary-foreground">
                        {feature}
                        <div className="ml-1">
                          {info.subfeatures[index] && (
                            <span className="text-xs text-muted-foreground"> then {info.subfeatures[index]}</span>
                          )}
                        </div>
                      </div>
                    ))}
                  </div>
                </div>

                <div className="mt-3">{renderTierAction(key)}</div>
              </div>
            );
          })}
        </div>
      </SettingsSection>

      {canManageBilling && !subscription?.cancelAtPeriodEnd && (
        <WorkspaceAddons
          workspaceId={workspace.id}
          currentTierKey={currentTierKey}
          activeAddonSlugs={workspace.addons}
          canManageBilling={canManageBilling}
          hasActiveSubscription={!!subscription}
          onError={setError}
        />
      )}
    </>
  );
}

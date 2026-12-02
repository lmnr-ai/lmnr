import { and, eq, inArray, or, sql } from "drizzle-orm";
import { type Stripe } from "stripe";
import { z } from "zod/v4";

import { deleteAllProjectsWorkspaceInfoFromCache } from "@/lib/actions/project";
import {
  deleteHardLimitNotification,
  invalidateProjectCacheForWorkspace,
  invalidateUsageWarningsCacheForWorkspace,
} from "@/lib/actions/usage/utils";
import { preservePrivacyModeOnDowngrade } from "@/lib/actions/workspace/settings";
import { invalidateWorkspaceMemberAccessCache } from "@/lib/authorization";
import { cache, WORKSPACE_BYTES_USAGE_CACHE_KEY } from "@/lib/cache";
import { db } from "@/lib/db/drizzle";
import {
  membersOfWorkspaces,
  subscriptionTiers,
  users,
  userSubscriptionInfo,
  workspaceAddons,
  workspaces,
  workspaceUsage,
  workspaceUsageLimits,
  workspaceUsageWarnings,
} from "@/lib/db/migrations/schema";

import { DATAPLANE_ADDON_LOOKUP_KEY, type PaidTier, TIER_CONFIG, type TierConfigEntry } from "./types";

interface ManageWorkspaceSubscriptionEventArgs {
  stripeCustomerId: string;
  productId: string;
  workspaceId: string;
  subscriptionId: string;
  cancel?: boolean;
}

// DB tier rows may carry either the old "Hobby" or the new "Starter" display name
// for the internal "hobby" tier; normalize both to the internal key.
const normalizeTierName = (name?: string | null): string | undefined => {
  const key = name?.trim().toLowerCase();
  return key === "starter" ? "hobby" : key;
};

export async function getUserSubscriptionInfo(
  email: string
): Promise<typeof userSubscriptionInfo.$inferSelect | undefined> {
  const existingStripeCustomers = await db
    .select()
    .from(userSubscriptionInfo)
    .innerJoin(users, eq(userSubscriptionInfo.userId, users.id))
    .where(eq(users.email, email));

  return existingStripeCustomers.length > 0 ? existingStripeCustomers[0].user_subscription_info : undefined;
}

export const manageWorkspaceSubscriptionEvent = async ({
  stripeCustomerId,
  productId,
  subscriptionId,
  workspaceId,
  cancel,
}: ManageWorkspaceSubscriptionEventArgs) => {
  await db
    .update(userSubscriptionInfo)
    .set({
      stripeCustomerId,
      activated: true,
    })
    .where(eq(userSubscriptionInfo.stripeCustomerId, stripeCustomerId));

  const workspace = await db.query.workspaces.findFirst({
    where: eq(workspaces.id, workspaceId),
    with: {
      subscriptionTier: true,
    },
  });
  const currentTier = normalizeTierName(workspace?.subscriptionTier?.name);

  const updatedRows = await db
    .update(workspaces)
    .set({
      subscriptionId,
      tierId: sql`CASE
      WHEN ${cancel ?? false} THEN 1
      ELSE (
        SELECT id
        FROM subscription_tiers
        WHERE stripe_product_id = ${productId})
      END
    `,
      // Only reset if all of:
      // - the workspace is on the free tier
      // - the update is not a cancellation
      // - the webhook event contains actual tier change
      ...(currentTier === "free" ? { resetTime: sql`now()` } : {}),
    })
    .where(eq(workspaces.id, workspaceId))
    .returning({ tierId: workspaces.tierId });

  if (workspace && currentTier === "free") {
    await db
      .insert(workspaceUsage)
      .values({
        workspaceId: workspace.id,
        bytes: 0,
        signalCost: 0,
        lastReportedDate: sql`date_trunc('day', now())`,
      })
      .onConflictDoUpdate({
        target: workspaceUsage.workspaceId,
        set: {
          bytes: 0,
          signalCost: 0,
          lastReportedDate: sql`date_trunc('day', now())`,
        },
      });
  }

  if (cancel) {
    await db.delete(workspaceUsage).where(eq(workspaceUsage.workspaceId, workspaceId));
  }
  await updateUsageCacheForWorkspace(workspaceId, true, true);
  if (updatedRows.length === 0) {
    return;
  }
  const newTierId = updatedRows[0].tierId;
  try {
    const newTier = await db.query.subscriptionTiers.findFirst({
      where: eq(subscriptionTiers.id, newTierId),
    });
    const newTierName = normalizeTierName(newTier?.name);
    const newPaidTier = ["hobby", "pro"].includes(newTierName ?? "") ? (newTierName as PaidTier) : undefined;
    const currentPaidTier = ["hobby", "pro"].includes(currentTier ?? "") ? (currentTier as PaidTier) : undefined;
    // Same-tier updates (card change, cancel-at-period-end) keep the allowance rows, and with
    // them last_notified_at, so owners already past an allowance aren't emailed again.
    const currentTierConfig =
      currentPaidTier && currentPaidTier !== newPaidTier ? TIER_CONFIG[currentPaidTier] : undefined;
    // Run limit and Hobby-overage-warning cleanup on every tier transition so that
    // cancellations (Hobby → Free) also clear Hobby-specific defaults. Otherwise a
    // later upgrade to Pro would inherit them.
    await clearLegacyHobbyHardLimit({
      workspaceId,
      newTierName: newPaidTier,
      currentTierName: currentPaidTier,
    });
    if (currentPaidTier === "hobby" && newPaidTier !== "hobby") {
      await clearHobbyOverageWarnings(workspaceId);
    }
    // A plan change must never lower Privacy Mode protection: stamp the
    // protection floor when an unset workspace leaves a default-ON tier for a
    // default-OFF one (e.g. Pro → Free).
    await preservePrivacyModeOnDowngrade(workspaceId, currentTier, newTierName);
    if (newPaidTier) {
      await insertNewTierUsageWarnings({
        workspaceId,
        newTierName: newPaidTier,
        newTierConfig: TIER_CONFIG[newPaidTier],
        currentTierConfig,
      });
    }
    await Promise.all([
      invalidateUsageWarningsCacheForWorkspace(workspaceId),
      invalidateProjectCacheForWorkspace(workspaceId),
      // Moving in or out of Free toggles the owner-only lock for workspaces that had a subscription.
      (currentTier === "free") !== (newTierName === "free")
        ? invalidateWorkspaceMemberAccessCache(workspaceId)
        : undefined,
    ]);
  } catch (e) {
    console.error(`Failed to sync usage warnings/limits for workspace ${workspaceId}, Error: ${e}`);
  }
};

// The workspaceId in subscription metadata is only a claim. Honor it when the workspace already
// carries this subscription, or when the paying customer is an owner/admin of that workspace.
export const isSubscriptionBoundToWorkspace = async ({
  workspaceId,
  subscriptionId,
  stripeCustomerId,
}: {
  workspaceId: string;
  subscriptionId: string;
  stripeCustomerId: string | undefined;
}): Promise<boolean> => {
  if (!z.guid().safeParse(workspaceId).success) return false;

  const workspace = await db.query.workspaces.findFirst({
    where: eq(workspaces.id, workspaceId),
    columns: { subscriptionId: true },
  });
  if (!workspace) return false;
  if (workspace.subscriptionId === subscriptionId) return true;
  if (!stripeCustomerId) return false;

  const [billingMember] = await db
    .select({ userId: membersOfWorkspaces.userId })
    .from(membersOfWorkspaces)
    .innerJoin(userSubscriptionInfo, eq(userSubscriptionInfo.userId, membersOfWorkspaces.userId))
    .where(
      and(
        eq(membersOfWorkspaces.workspaceId, workspaceId),
        eq(userSubscriptionInfo.stripeCustomerId, stripeCustomerId),
        inArray(membersOfWorkspaces.memberRole, ["owner", "admin"])
      )
    )
    .limit(1);
  return !!billingMember;
};

export const getIdFromStripeObject = (stripeObject: string | { id: string } | null): string | undefined => {
  if (typeof stripeObject === "string") {
    return stripeObject;
  }
  return stripeObject?.id;
};

// This function updates the cache used on the backend,
// but since Stripe as a feature assumes production, we assume
// shared Redis cache as well.
const updateUsageCacheForWorkspace = async (workspaceId: string, hasBytes: boolean, _hasSignalRuns: boolean) => {
  if (hasBytes) {
    await cache.remove(`${WORKSPACE_BYTES_USAGE_CACHE_KEY}:${workspaceId}`);
  }
  await deleteAllProjectsWorkspaceInfoFromCache(workspaceId);
};

type SubscriptionEvent =
  | Stripe.CustomerSubscriptionUpdatedEvent
  | Stripe.CustomerSubscriptionDeletedEvent
  | Stripe.CustomerSubscriptionCreatedEvent;

export const handleSubscriptionChange = async (event: SubscriptionEvent, cancel: boolean = false) => {
  const subscription = event.data.object;
  const status = subscription.status;
  if (["past_due", "unpaid", "paused"].includes(status)) {
    // https://docs.stripe.com/customer-management/integrate-customer-portal#webhooks
    // this does not include `canceled` status, because if `cancel_at_period_end` is set,
    // the subscription will not be canceled immediately and the `deleted` event will be sent eventually.
    console.log(`Subscription ${subscription.id} status changed to`, status);
    return;
  }
  const stripeCustomerId = getIdFromStripeObject(subscription.customer);
  const workspaceId = subscription.metadata?.workspaceId;
  if (
    workspaceId &&
    !(await isSubscriptionBoundToWorkspace({ workspaceId, subscriptionId: subscription.id, stripeCustomerId }))
  ) {
    console.warn(
      `Ignoring subscription ${subscription.id}: customer ${stripeCustomerId} is not a billing member of workspace ${workspaceId}`
    );
    return;
  }
  // A tier switch is performed in two separate Stripe update calls, so this handler may fire
  // in an intermediate state (e.g. old flat price + new metered items). Only use non-metered
  // items for tier resolution: metered overage prices are on different products that have no
  // entry in subscription_tiers and would corrupt the tierId lookup.
  const flatItems = subscription.items.data
    .filter((item) => item.price.recurring?.usage_type !== "metered")
    .filter((item) => item.price.lookup_key !== DATAPLANE_ADDON_LOOKUP_KEY)
    .filter((item) => item.deleted === undefined);
  const tierItems = flatItems.length > 0 ? flatItems : subscription.items.data;

  for (const subscriptionItem of tierItems) {
    if (!subscriptionItem.plan.product) {
      console.log(`subscription updated event. No product found. subscriptionItem: ${subscriptionItem}`);
      continue;
    }
    const productId = getIdFromStripeObject(subscriptionItem.plan.product);

    if (!stripeCustomerId) {
      console.log(`subscription updated event. No stripeCustomerId found.`);
      continue;
    }
    if (!productId) {
      console.log(`subscription updated event. No productId found.`);
      continue;
    }
    if (cancel) {
      console.log(`Subscription ${subscription.id} canceled. productId`, productId);
      if (!workspaceId) {
        console.log(`subscription updated event. No workspaceId found. subscriptionId: ${subscription.id}`);
        continue;
      }
      await manageWorkspaceSubscriptionEvent({
        stripeCustomerId,
        productId,
        workspaceId,
        subscriptionId: subscription.id,
        cancel: true,
      });
      return;
    }

    // A Starter trial is a "trialing" subscription and gets the tier like a paid one.
    if (["active", "trialing"].includes(status) && stripeCustomerId && productId) {
      console.log(`Subscription ${subscription.id} ${status}. productId`, productId);
      try {
        if (!workspaceId) {
          console.log(`subscription updated event. No workspaceId found. subscriptionId: ${subscription.id}`);
          continue;
        }
        await manageWorkspaceSubscriptionEvent({
          stripeCustomerId,
          productId,
          workspaceId,
          subscriptionId: subscription.id,
        });
      } catch (error) {
        console.error(`Error managing subscription event`, error);
        throw error;
      }
    }
  }

  if (workspaceId) {
    const hasDataplaneAddon = subscription.items.data.some(
      (item) => item.price.lookup_key === DATAPLANE_ADDON_LOOKUP_KEY
    );
    if (!cancel && status === "active") {
      if (hasDataplaneAddon) {
        await db
          .insert(workspaceAddons)
          .values({
            workspaceId,
            addonSlug: "data-plane",
          })
          .onConflictDoNothing();
        console.log(`Data plane addon added to workspace ${workspaceId}`);
      } else {
        await db
          .delete(workspaceAddons)
          .where(and(eq(workspaceAddons.workspaceId, workspaceId), eq(workspaceAddons.addonSlug, "data-plane")));
      }
    } else if (cancel) {
      await db
        .delete(workspaceAddons)
        .where(and(eq(workspaceAddons.workspaceId, workspaceId), eq(workspaceAddons.addonSlug, "data-plane")));
      console.log(`Data plane addon removed from workspace ${workspaceId} due to cancellation`);
    }
  }
};

export const handleInvoiceFinalized = async (
  workspaceId: string,
  hasBytes: boolean,
  hasSignalRuns: boolean,
  newStartTime: Date | null,
  // Keep the exact start instead of rounding down to midnight UTC. Trial conversion needs it:
  // rounding would count trial usage from earlier that day toward the first paid period.
  { exactStart = false }: { exactStart?: boolean } = {}
) => {
  const resetDateRaw = newStartTime ? newStartTime.toISOString() : sql`now()`;
  const resetDate = sql`${resetDateRaw}::timestamptz`;
  await db
    .insert(workspaceUsage)
    .values({
      workspaceId: workspaceId,
      bytes: 0,
      signalCost: 0,
      lastReportedDate: sql`date_trunc('day', ${resetDate})`,
    })
    .onConflictDoUpdate({
      target: workspaceUsage.workspaceId,
      set: {
        lastReportedDate: sql`date_trunc('day', ${resetDate})`,
        ...(hasBytes ? { bytes: 0 } : {}),
        ...(hasSignalRuns ? { signalCost: 0 } : {}),
      },
    });
  // The app-server's billing periods are monthly anniversaries of reset_time, so the invoice path
  // keeps the workspace's time of day: rounding to midnight would move the boundary back and count
  // the hours before it in both periods. A no-op for workspaces already reset at midnight.
  const nextResetTime = exactStart
    ? resetDate
    : sql`date_trunc('day', ${resetDate}) + (${workspaces.resetTime} - date_trunc('day', ${workspaces.resetTime}))`;
  await db
    .update(workspaces)
    .set({
      resetTime: sql`GREATEST(${workspaces.resetTime}, ${nextResetTime})`,
    })
    .where(eq(workspaces.id, workspaceId));
  await updateUsageCacheForWorkspace(workspaceId, hasBytes, hasSignalRuns);
};

// Extra overage warnings fired on Hobby so users accumulating a large overage
// bill are nudged before it grows further. The signal
// threshold is in micro-USD (1e-6 USD): $25
const HOBBY_OVERAGE_WARNING_SIGNAL_COST_MICRO_USD = 25_000_000;
const HOBBY_OVERAGE_WARNING_BYTES = 40 * 1024 ** 3; // 40 GiB

// Earlier Hobby defaults still present on existing workspaces: a $100 Signals
// warning and a $100 Signals hard limit. New Hobby workspaces get neither, but
// both are still cleared when a workspace leaves Hobby.
const LEGACY_HOBBY_OVERAGE_WARNING_SIGNAL_COST_MICRO_USD = 100_000_000;
const LEGACY_HOBBY_DEFAULT_HARD_LIMIT_SIGNAL_COST_MICRO_USD = 100_000_000;

const insertNewTierUsageWarnings = async ({
  workspaceId,
  newTierName,
  newTierConfig,
  currentTierConfig,
}: {
  workspaceId: string;
  newTierName: PaidTier;
  newTierConfig: TierConfigEntry;
  currentTierConfig?: TierConfigEntry;
}) => {
  // Each paid tier warns when its included allowances run out; on a tier change the old tier's rows go.
  if (currentTierConfig) {
    await db
      .delete(workspaceUsageWarnings)
      .where(
        and(
          eq(workspaceUsageWarnings.workspaceId, workspaceId),
          or(
            and(
              eq(workspaceUsageWarnings.usageItem, "bytes"),
              eq(workspaceUsageWarnings.limitValue, currentTierConfig.includedBytes)
            ),
            and(
              eq(workspaceUsageWarnings.usageItem, "signal_cost"),
              eq(workspaceUsageWarnings.limitValue, currentTierConfig.includedSignalCostMicroUsd)
            )
          )
        )
      );
  }

  const values = [
    {
      workspaceId,
      usageItem: "bytes",
      limitValue: newTierConfig.includedBytes,
    },
  ];
  if (newTierConfig.includedSignalCostMicroUsd > 0) {
    values.push({
      workspaceId,
      usageItem: "signal_cost",
      limitValue: newTierConfig.includedSignalCostMicroUsd,
    });
  }
  if (newTierName === "hobby") {
    values.push(
      {
        workspaceId,
        usageItem: "signal_cost",
        limitValue: HOBBY_OVERAGE_WARNING_SIGNAL_COST_MICRO_USD,
      },
      {
        workspaceId,
        usageItem: "bytes",
        limitValue: HOBBY_OVERAGE_WARNING_BYTES,
      }
    );
  }

  await db.insert(workspaceUsageWarnings).values(values).onConflictDoNothing();
};

// Clear the Hobby-only overage warning rows when a workspace transitions out of Hobby.
// Matched on exact default values so user-adjusted thresholds are preserved.
const clearHobbyOverageWarnings = async (workspaceId: string) => {
  await db
    .delete(workspaceUsageWarnings)
    .where(
      and(
        eq(workspaceUsageWarnings.workspaceId, workspaceId),
        eq(workspaceUsageWarnings.usageItem, "signal_cost"),
        inArray(workspaceUsageWarnings.limitValue, [
          HOBBY_OVERAGE_WARNING_SIGNAL_COST_MICRO_USD,
          LEGACY_HOBBY_OVERAGE_WARNING_SIGNAL_COST_MICRO_USD,
        ])
      )
    );
  await db
    .delete(workspaceUsageWarnings)
    .where(
      and(
        eq(workspaceUsageWarnings.workspaceId, workspaceId),
        eq(workspaceUsageWarnings.usageItem, "bytes"),
        eq(workspaceUsageWarnings.limitValue, HOBBY_OVERAGE_WARNING_BYTES)
      )
    );
};

// No tier gets a default hard limit. Clears the legacy Hobby default Signals hard limit on
// every transition out of Hobby, including Hobby → Free on cancellation, so it can't
// re-apply on a later upgrade. Matched on the exact default so user-set limits survive.
const clearLegacyHobbyHardLimit = async ({
  workspaceId,
  newTierName,
  currentTierName,
}: {
  workspaceId: string;
  newTierName?: PaidTier;
  currentTierName?: PaidTier;
}) => {
  if (currentTierName !== "hobby" || newTierName === "hobby") return;
  const deleted = await db
    .delete(workspaceUsageLimits)
    .where(
      and(
        eq(workspaceUsageLimits.workspaceId, workspaceId),
        eq(workspaceUsageLimits.limitType, "signal_cost"),
        eq(workspaceUsageLimits.limitValue, LEGACY_HOBBY_DEFAULT_HARD_LIMIT_SIGNAL_COST_MICRO_USD)
      )
    )
    .returning({ id: workspaceUsageLimits.id });
  // Mirror the user-facing delete path: clearing a hard limit must also drop the dedup
  // stamp so a limit set later starts fresh. Best-effort: the limit delete already
  // committed, and a throw here would skip the warnings sync + cache invalidations in
  // the caller's try block.
  if (deleted.length > 0) {
    try {
      await deleteHardLimitNotification(workspaceId, "signal_cost");
    } catch (e) {
      console.error("Failed to clear hard-limit dedup row on legacy Hobby limit delete, continuing", e);
    }
  }
};

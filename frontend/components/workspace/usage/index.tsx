"use client";

import { ArrowRight } from "lucide-react";
import Link from "next/link";
import { useEffect, useMemo } from "react";
import useSWR from "swr";

import LockedSettingsSection from "@/components/settings/role-lock/locked-section";
import { SettingsSection, SettingsSectionHeader } from "@/components/settings/settings-section";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { type ActiveTrialInfo } from "@/lib/actions/checkout/types";
import { type UsageBreakdown, type WorkspaceStats } from "@/lib/actions/usage/types";
import { swrFetcher } from "@/lib/api/fetch-api";
import { TIERS } from "@/lib/billing/tiers";
import { Feature } from "@/lib/features/features";
import { track } from "@/lib/posthog";
import { type Workspace, WorkspaceTier } from "@/lib/workspaces/types";

import LimitsSettings, { LIMITS_DESCRIPTION } from "./limits";
import UsageMeterCard from "./meter";
import PlanOverview from "./plan-overview";
import TrialUsageNotice from "./trial-usage-notice";
import { dataStatRows, signalStatRows } from "./usage-stats";
import {
  buildUsageModel,
  DATA_COLOR,
  formatDay,
  formatGB,
  formatGBTick,
  formatUsd,
  formatUsdTick,
  GB_IN_BYTES,
  SIGNALS_COLOR,
} from "./utils";
import WarningsSettings, { WARNINGS_DESCRIPTION } from "./warnings";

const NO_DAYS: UsageBreakdown["days"] = [];

interface WorkspaceUsageProps {
  workspaceStats: WorkspaceStats | null;
  workspace: Workspace;
  isOwner: boolean;
  trial: ActiveTrialInfo | null;
}

export default function WorkspaceUsage({ workspaceStats, workspace, isOwner, trial }: WorkspaceUsageProps) {
  useEffect(() => {
    track("usage", "page_viewed");
  }, []);
  const featureFlags = useFeatureFlags();
  const { data: breakdown, error } = useSWR<UsageBreakdown>(
    `/api/workspaces/${workspace.id}/usage-breakdown`,
    swrFetcher
  );

  const model = useMemo(
    () => buildUsageModel(workspaceStats, breakdown, trial?.endsAt),
    [workspaceStats, breakdown, trial?.endsAt]
  );
  const { tier, cycle, bill } = model;
  const isPaid = tier === "hobby" || tier === "pro";
  const daysLeft = cycle.remainingDays;

  // On error, render empty charts rather than an endless skeleton.
  const days = breakdown?.days ?? (error ? NO_DAYS : undefined);
  const dataDays = useMemo(
    () =>
      days?.map((d) => ({ date: d.date, value: d.bytes / GB_IN_BYTES, compressed: d.compressedBytes / GB_IN_BYTES })),
    [days]
  );
  const signalDays = useMemo(
    () => days?.map((d) => ({ date: d.date, value: d.signalCostMicroUsd / 1_000_000 })),
    [days]
  );

  const dates = `${formatDay(cycle.start)} – ${formatDay(cycle.end)}`;
  const countdown = `${daysLeft} ${daysLeft === 1 ? "day" : "days"}`;
  const cycleRange = `${dates} · resets in ${countdown}`;
  const cycleLabel = trial
    ? `Trial ${dates} · ends in ${countdown}`
    : `${tier === "free" ? "Usage period" : "Billing cycle"} ${cycleRange}`;

  return (
    <>
      <SettingsSectionHeader title="Usage" description="Monitor your workspace usage" />

      {trial && <TrialUsageNotice trial={trial} />}
      {isPaid && bill && (
        <PlanOverview
          tier={tier}
          bill={bill}
          model={model}
          period={trial ? cycleLabel : cycleRange}
          trialEndsAt={trial?.endsAt}
        />
      )}

      <SettingsSection>
        {!(isPaid && bill) && (
          <p className="text-sm text-muted-foreground">
            {tier === "free"
              ? `${cycleLabel}. The Free plan is never billed. Data stops once the included amount is used up, and Signals aren't included.`
              : cycleLabel}
          </p>
        )}
        {error && <p className="text-sm text-destructive-text">Failed to load daily usage.</p>}
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <UsageMeterCard
            title="Data ingestion"
            meter={model.data}
            days={dataDays}
            cycle={cycle}
            color={DATA_COLOR}
            format={formatGB}
            formatTick={formatGBTick}
            stats={dataStatRows(dataDays, formatGB, model.compression)}
          />
          <UsageMeterCard
            title="Signals usage"
            meter={model.signals}
            days={signalDays}
            cycle={cycle}
            color={SIGNALS_COLOR}
            format={formatUsd}
            formatTick={formatUsdTick}
            stats={signalStatRows(breakdown, !!error)}
          />
        </div>
      </SettingsSection>

      {featureFlags[Feature.SUBSCRIPTION] && !isPaid && (
        <SettingsSection>
          <SettingsSectionHeader size="sm" title="Billing" description="Need to upgrade or manage your subscription?" />
          <Link
            href="?tab=billing"
            className="text-primary-text hover:underline inline-flex items-center gap-1 text-sm w-fit"
          >
            Go to Billing
            <ArrowRight className="h-3.5 w-3.5" />
          </Link>
        </SettingsSection>
      )}

      {workspace.tierName !== WorkspaceTier.FREE &&
        (isOwner ? (
          <WarningsSettings workspaceId={workspace.id} />
        ) : (
          <LockedSettingsSection title="Email warnings" description={WARNINGS_DESCRIPTION} lock="owner" />
        ))}

      {workspace.tierName !== WorkspaceTier.FREE &&
        tier &&
        (isOwner ? (
          <LimitsSettings
            workspaceId={workspace.id}
            tierIncludedDataGB={model.data.included ?? TIERS[tier].includedBytesGB}
            tierIncludedSignalCostMicroUsd={(model.signals.included ?? 0) * 1_000_000}
          />
        ) : (
          <LockedSettingsSection title="Hard limits" description={LIMITS_DESCRIPTION} lock="owner" />
        ))}
    </>
  );
}

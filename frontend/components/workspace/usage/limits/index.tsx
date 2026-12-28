"use client";

import { useRouter } from "next/navigation";
import { useCallback } from "react";
import useSWR from "swr";

import { SettingsSection, SettingsSectionHeader } from "@/components/settings/settings-section";
import { type WorkspaceUsageLimit } from "@/lib/actions/usage/custom-usage-limits";
import { swrFetcher } from "@/lib/api/fetch-api";

import LimitRow from "./limit-row";

export const LIMITS_DESCRIPTION =
  "When a limit is reached, new data ingestion or signal usage will be rejected until the next billing cycle.";

interface LimitsSettingsProps {
  workspaceId: string;
  tierIncludedDataGB: number;
  tierIncludedSignalCostMicroUsd: number;
}

const GB_IN_BYTES = 1024 * 1024 * 1024;

export default function LimitsSettings({
  workspaceId,
  tierIncludedDataGB,
  tierIncludedSignalCostMicroUsd,
}: LimitsSettingsProps) {
  const router = useRouter();
  const { data: limits = [], mutate } = useSWR<WorkspaceUsageLimit[]>(
    `/api/workspaces/${workspaceId}/usage-limits`,
    swrFetcher
  );

  const handleUpdate = useCallback(() => {
    mutate();
    router.refresh();
  }, [mutate, router]);

  const bytesLimit = limits.find((l) => l.limitType === "bytes");
  const signalCostLimit = limits.find((l) => l.limitType === "signal_cost");

  return (
    <SettingsSection>
      <SettingsSectionHeader size="sm" title="Hard limits" description={LIMITS_DESCRIPTION} />
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <LimitRow
          workspaceId={workspaceId}
          limitType="bytes"
          label="Data ingestion"
          currentValue={bytesLimit?.limitValue ?? null}
          unit="GB"
          includedLabel={`${tierIncludedDataGB} GB`}
          includedRawValue={tierIncludedDataGB * GB_IN_BYTES}
          toDisplayValue={(raw) => Math.round((raw / GB_IN_BYTES) * 100) / 100}
          toRawValue={(display) => Math.round(display * GB_IN_BYTES)}
          onUpdate={handleUpdate}
        />
        <LimitRow
          workspaceId={workspaceId}
          limitType="signal_cost"
          label="Signals usage"
          currentValue={signalCostLimit?.limitValue ?? null}
          unit="USD"
          includedLabel={
            tierIncludedSignalCostMicroUsd > 0
              ? `$${(tierIncludedSignalCostMicroUsd / 1_000_000).toLocaleString("en-US")}`
              : undefined
          }
          includedRawValue={tierIncludedSignalCostMicroUsd}
          toDisplayValue={(raw) => Math.round((raw / 1_000_000) * 100) / 100}
          toRawValue={(display) => Math.round(display * 1_000_000)}
          onUpdate={handleUpdate}
        />
      </div>
    </SettingsSection>
  );
}

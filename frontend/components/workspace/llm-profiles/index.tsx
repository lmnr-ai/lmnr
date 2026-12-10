"use client";

import { isEmpty } from "lodash";
import { Trash2 } from "lucide-react";
import { useState } from "react";
import useSWR from "swr";

import {
  SettingsSection,
  SettingsSectionHeader,
  SettingsTable,
  SettingsTableRow,
} from "@/components/settings/settings-section";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useFeatureFlags } from "@/contexts/feature-flags-context";
import { type ListedLlmProfile, PROVIDER_LABELS } from "@/lib/actions/llm-profiles/schema";
import { swrFetcher } from "@/lib/api/fetch-api";
import { Feature } from "@/lib/features/features";

import DeleteProfileDialog from "./delete-profile-dialog";
import ManageProfileSheet from "./manage-profile-sheet";
import { ProviderIcon } from "./provider-icon";

interface LlmProfilesProps {
  workspaceId: string;
}

export default function LlmProfiles({ workspaceId }: LlmProfilesProps) {
  const { data, isLoading, mutate } = useSWR<ListedLlmProfile[]>(
    `/api/workspaces/${workspaceId}/llm-profiles`,
    swrFetcher
  );
  const [editTarget, setEditTarget] = useState<ListedLlmProfile | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<ListedLlmProfile | null>(null);
  const isCloud = useFeatureFlags()[Feature.LAMINAR_CLOUD];

  // Fresh model usage for the open profile, since the editor blocks removing a pinned model.
  const editing = data?.find((p) => p.id === editTarget?.id) ?? editTarget;

  const openEditor = (profile: ListedLlmProfile | null) => {
    setEditTarget(profile);
    setSheetOpen(true);
    if (profile) mutate();
  };

  return (
    <SettingsSection>
      <SettingsSectionHeader
        title="LLM Profiles"
        description={
          isCloud
            ? "Provider credentials and models that playgrounds run on."
            : "Provider credentials and models that playgrounds and signals run on."
        }
      />
      <Button variant="outline" icon="plus" className="w-fit" onClick={() => openEditor(null)}>
        Profile
      </Button>
      <SettingsTable
        headers={["Name", "Provider", "Models", ""]}
        colSpan={4}
        isLoading={isLoading}
        isEmpty={isEmpty(data)}
        emptyMessage="No LLM profiles yet."
      >
        {data?.map((profile) => (
          <SettingsTableRow
            key={profile.id}
            className="cursor-pointer hover:overlay-hover"
            onClick={() => openEditor(profile)}
          >
            <td className="px-4 min-w-40 text-sm font-medium">{profile.name}</td>
            <td className="px-4 text-sm text-muted-foreground whitespace-nowrap">
              <span className="inline-flex items-center gap-2">
                <ProviderIcon provider={profile.provider} />
                {PROVIDER_LABELS[profile.provider]}
              </span>
            </td>
            {/* max-w-0 lets the column take the leftover width instead of growing to fit long model ids. */}
            <td className="px-4 w-full max-w-0">
              <div className="flex flex-wrap gap-1 py-2">
                {profile.models.map((model) => (
                  <Badge
                    key={model}
                    variant="outline"
                    className="h-5 max-w-full px-1.5 text-xs font-normal"
                    title={model}
                  >
                    <span className="truncate">{model}</span>
                  </Badge>
                ))}
              </div>
            </td>
            <td className="px-4">
              <div className="flex justify-end">
                <Button
                  aria-label="Delete"
                  variant="ghost"
                  size="sm"
                  className="h-8 w-8 p-0"
                  onClick={(e) => {
                    e.stopPropagation();
                    setDeleteTarget(profile);
                  }}
                >
                  <Trash2 size={14} />
                </Button>
              </div>
            </td>
          </SettingsTableRow>
        ))}
      </SettingsTable>

      <ManageProfileSheet
        workspaceId={workspaceId}
        profile={editing}
        open={sheetOpen}
        onOpenChange={(open) => {
          setSheetOpen(open);
          if (!open) setEditTarget(null);
        }}
        onSaved={() => {
          mutate();
          setSheetOpen(false);
          setEditTarget(null);
        }}
      />
      <DeleteProfileDialog
        workspaceId={workspaceId}
        profile={deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onDeleted={() => mutate()}
      />
    </SettingsSection>
  );
}

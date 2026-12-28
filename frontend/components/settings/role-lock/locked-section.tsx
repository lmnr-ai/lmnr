import { Lock } from "lucide-react";

import RoleLocked from "@/components/settings/role-lock";
import { SettingsSectionHeader } from "@/components/settings/settings-section";

import { type RoleLock } from "./types";

interface LockedSettingsSectionProps {
  title: string;
  description?: string;
  lock: RoleLock;
}

// Stands in for a section the viewer's role can't use: its content is not rendered or fetched.
export default function LockedSettingsSection({ title, description, lock }: LockedSettingsSectionProps) {
  return (
    <RoleLocked lock={lock} side="top" className="flex w-full">
      <div
        aria-disabled
        className="flex w-full items-start justify-between gap-4 rounded-md border border-dashed p-4 opacity-60"
      >
        <SettingsSectionHeader size="sm" title={title} description={description} />
        <Lock className="size-4 shrink-0 text-muted-foreground" />
      </div>
    </RoleLocked>
  );
}

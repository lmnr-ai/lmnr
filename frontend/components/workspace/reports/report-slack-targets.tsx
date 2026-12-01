"use client";

import SlackChannelPicker, { type SlackChannelSelection } from "@/components/settings/alerts/slack-channel-picker";
import { Label } from "@/components/ui/label";
import { type SlackChannel } from "@/lib/actions/slack";
import { type Project } from "@/lib/workspaces/types";

import TargetProjectsSelect from "./target-projects-select";

export interface ReportSlackChannel extends SlackChannelSelection {
  projectIds: string[] | null;
}

interface ReportSlackTargetsProps {
  channels?: SlackChannel[];
  isLoading: boolean;
  value: ReportSlackChannel[];
  onChange: (value: ReportSlackChannel[]) => void;
  projects: Project[];
  excludedProjectIds: string[];
}

export default function ReportSlackTargets({
  channels,
  isLoading,
  value,
  onChange,
  projects,
  excludedProjectIds,
}: ReportSlackTargetsProps) {
  const handleChannelsChange = (selection: SlackChannelSelection[]) => {
    const current = new Map(value.map((c) => [c.id, c]));
    onChange(selection.map((c) => ({ ...c, projectIds: current.get(c.id)?.projectIds ?? null })));
  };

  const setProjects = (channelId: string, projectIds: string[] | null) => {
    onChange(value.map((c) => (c.id === channelId ? { ...c, projectIds } : c)));
  };

  return (
    <div className="grid gap-2">
      <Label className="text-xs font-normal text-muted-foreground">Slack channels</Label>
      <SlackChannelPicker
        channels={channels}
        isLoading={isLoading}
        value={value}
        onChange={handleChannelsChange}
        placeholder="Search for channels..."
      />
      {value.length > 0 && projects.length > 1 && (
        <div className="flex flex-col rounded-md border divide-y">
          {value.map((channel) => (
            <div key={channel.id} className="flex items-center justify-between gap-2 px-3 py-2 text-sm">
              <span className="truncate">#{channel.name}</span>
              <TargetProjectsSelect
                projects={projects}
                excludedProjectIds={excludedProjectIds}
                value={channel.projectIds}
                onChange={(projectIds) => setProjects(channel.id, projectIds)}
              />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

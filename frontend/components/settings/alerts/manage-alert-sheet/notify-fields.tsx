"use client";

import { Loader2, Mail, Send } from "lucide-react";
import { useEffect, useState } from "react";
import { Controller, useFormContext } from "react-hook-form";
import useSWR from "swr";

import { Button } from "@/components/ui/button";
import { IconSlack } from "@/components/ui/icons";
import { Switch } from "@/components/ui/switch";
import { type SlackChannel } from "@/lib/actions/slack";
import { fetchApi, swrFetcher } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";

import SlackChannelPicker from "../slack-channel-picker";
import { type AlertFormValues } from "./types";

interface NotifyFieldsProps {
  workspaceId: string;
  userEmail: string;
  /** Null when the workspace has no Slack connection. */
  integrationId?: string | null;
}

export default function NotifyFields({ workspaceId, userEmail, integrationId }: NotifyFieldsProps) {
  const { toast } = useToast();
  const { control, watch } = useFormContext<AlertFormValues>();
  const [signalName, slackChannels] = watch(["signalName", "slackChannels"]);
  const [isTesting, setIsTesting] = useState(false);

  const { data, isLoading } = useSWR<{ channels: SlackChannel[]; rateLimited: boolean }>(
    integrationId ? `/api/workspaces/${workspaceId}/slack/channels` : null,
    swrFetcher
  );

  useEffect(() => {
    if (data?.rateLimited) {
      toast({
        title: "Slack channel list may be incomplete",
        description: "Slack rate-limited the request. Some channels may not appear in the picker.",
      });
    }
  }, [data, toast]);

  const sendTest = async () => {
    setIsTesting(true);
    const results = await Promise.all(
      slackChannels.map((channel) =>
        fetchApi(`/api/workspaces/${workspaceId}/slack/channels/${channel.id}/test`, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ eventName: signalName || "Signal alert" }),
        })
      )
    );
    setIsTesting(false);
    const failed = slackChannels.filter((_, i) => results[i].error !== null);
    if (failed.length === 0) {
      toast({ title: "Test sent", description: "Check the selected Slack channels." });
      return;
    }
    // Name the channels that missed it, so a retry is not mistaken for a resend to the rest.
    const error = results.find((result) => result.error !== null)?.error;
    toast({
      variant: "destructive",
      title: failed.length === slackChannels.length ? "Test not sent" : "Test sent to some channels",
      description: `Not sent to ${failed.map((c) => `#${c.name}`).join(", ")}. ${error}`,
    });
  };

  return (
    <div className="flex flex-col gap-4">
      <Controller
        name="emailEnabled"
        control={control}
        render={({ field }) => (
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-3">
              <Mail className="size-4 text-muted-foreground" />
              <div className="flex items-baseline gap-2">
                <p className="text-sm font-medium">Email</p>
                <p className="text-xs text-muted-foreground">{userEmail}</p>
              </div>
            </div>
            <Switch checked={field.value} onCheckedChange={field.onChange} aria-label="Email" />
          </div>
        )}
      />
      <div className="grid gap-2">
        <div className="flex items-center gap-3">
          <IconSlack className="size-4 shrink-0 text-muted-foreground" />
          <p className="text-sm font-medium">Slack channels</p>
        </div>
        {integrationId ? (
          <Controller
            name="slackChannels"
            control={control}
            render={({ field }) => (
              <div className="flex items-center gap-2 pl-7">
                <SlackChannelPicker
                  className="flex-1"
                  channels={data?.channels}
                  isLoading={isLoading}
                  value={field.value}
                  onChange={field.onChange}
                  placeholder="Search for channels..."
                />
                <Button
                  type="button"
                  variant="outline"
                  className="shrink-0 gap-2"
                  disabled={field.value.length === 0 || isTesting}
                  onClick={sendTest}
                >
                  {isTesting ? <Loader2 className="size-3.5 animate-spin" /> : <Send className="size-3.5" />}
                  Send test
                </Button>
              </div>
            )}
          />
        ) : (
          <p className="pl-7 text-xs text-muted-foreground">Connect Slack on this page to send alerts to a channel.</p>
        )}
      </div>
    </div>
  );
}

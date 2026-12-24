"use client";

import { Bell } from "lucide-react";
import useSWR from "swr";

import { formatNotification } from "@/components/notifications/notification-panel";
import { isQuietReport } from "@/components/notifications/notification-panel/utils";
import { useNotificationPanelStore } from "@/components/notifications/notification-store";
import { useProjectContext } from "@/contexts/project-context";
import { type WebNotification } from "@/lib/actions/notifications";
import { swrFetcher } from "@/lib/api/fetch-api";
import { track } from "@/lib/posthog";
import { cn } from "@/lib/utils";

const NotificationTrigger = () => {
  const { workspace, project } = useProjectContext();
  const { isOpen, toggle } = useNotificationPanelStore();

  const swrKey = workspace && project ? `/api/workspaces/${workspace.id}/notifications?projectId=${project.id}` : null;
  const { data: notifications } = useSWR<WebNotification[]>(swrKey, swrFetcher);

  // Quiet reports are hidden from the panel, so they are never seen and marked read.
  const hasUnread =
    notifications?.some((n) => {
      if (n.isRead) return false;
      const formatted = formatNotification(n);
      return formatted !== null && !isQuietReport(formatted);
    }) ?? false;

  const handleClick = () => {
    // Fire only on open — collapse is less interesting for reach tracking.
    if (!isOpen) {
      track("notifications", "panel_opened", { hasUnread });
    }
    toggle();
  };

  return (
    <button
      onClick={handleClick}
      className={cn(
        "relative flex items-center justify-center size-8 rounded-full",
        "text-secondary-foreground hover:overlay-hover",
        isOpen && "overlay-selected"
      )}
    >
      <Bell className="size-4" />
      {hasUnread && <span className="absolute top-0.5 right-0.5 size-1.5 rounded-full bg-orange-500" />}
    </button>
  );
};

export default NotificationTrigger;

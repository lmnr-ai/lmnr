import { HelpCircle } from "lucide-react";

import { Tooltip, TooltipContent, TooltipPortal, TooltipTrigger } from "@/components/ui/tooltip";
import { formatRelativeTime, formatTimestamp } from "@/lib/utils";

// last_used_at is only written since tracking shipped, so null can't tell "never used" from "used before that".
const UNKNOWN_HINT = "The key was last used before key usage tracking was added, or never used.";

export function LastUsedCell({ lastUsedAt }: { lastUsedAt: string | null }) {
  if (!lastUsedAt) {
    return (
      <span className="inline-flex items-center gap-1">
        Unknown
        <Tooltip>
          <TooltipTrigger asChild>
            <button type="button" aria-label="Why is this unknown?" className="cursor-help">
              <HelpCircle className="size-3.5" />
            </button>
          </TooltipTrigger>
          <TooltipPortal>
            <TooltipContent className="max-w-64">{UNKNOWN_HINT}</TooltipContent>
          </TooltipPortal>
        </Tooltip>
      </span>
    );
  }

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span>{formatRelativeTime(lastUsedAt)}</span>
      </TooltipTrigger>
      <TooltipPortal>
        <TooltipContent>{formatTimestamp(lastUsedAt)}</TooltipContent>
      </TooltipPortal>
    </Tooltip>
  );
}

import { Badge } from "@/components/ui/badge";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

export function ExpiresCell({ expiresAt }: { expiresAt: string | null }) {
  if (!expiresAt) return "Never";

  const date = new Date(expiresAt);
  // Fixed locale and zone: this is server-rendered, and the browser's locale would not hydrate.
  const dateLabel = date.toLocaleDateString("en-US", {
    year: "numeric",
    month: "short",
    day: "numeric",
    timeZone: "UTC",
  });

  if (date >= new Date()) return dateLabel;

  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Badge
          variant="outline"
          className="rounded-full font-medium border-destructive-border/30 bg-destructive/8 text-destructive-text"
        >
          Expired
        </Badge>
      </TooltipTrigger>
      <TooltipContent>Expired on {dateLabel}</TooltipContent>
    </Tooltip>
  );
}

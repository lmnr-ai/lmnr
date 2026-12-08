import { Sparkles } from "lucide-react";

import { cn } from "@/lib/utils";

interface AiMatchPreviewProps {
  confidence: number;
  // Absent under PII masking, where trace text is withheld.
  preview?: string;
  className?: string;
}

// An AI search result: how confident the match is and how the trace starts.
export function AiMatchPreview({ confidence, preview, className }: AiMatchPreviewProps) {
  return (
    <span className={cn("flex gap-1.5 min-w-0 items-center", className)}>
      <span
        className="shrink-0 inline-flex items-center gap-1 px-1.5 py-px text-[11px] font-medium text-primary-text bg-primary/10 rounded-full leading-normal whitespace-nowrap"
        title="AI search confidence that this trace matches the question"
      >
        <Sparkles className="size-3" />
        {Math.round(confidence * 100)}%
      </span>
      <span className="whitespace-normal break-words text-xs line-clamp-2 text-secondary-foreground">
        {preview ?? <span className="text-muted-foreground">Trace text hidden</span>}
      </span>
    </span>
  );
}

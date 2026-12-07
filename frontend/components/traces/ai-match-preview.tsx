import { Sparkles } from "lucide-react";

import { cn } from "@/lib/utils";

interface AiMatchPreviewProps {
  confidence: number;
  // Absent under PII masking, where step text is withheld.
  step?: string;
  className?: string;
}

// The best-matching step of an AI search result and how confident the match is.
export function AiMatchPreview({ confidence, step, className }: AiMatchPreviewProps) {
  return (
    <span className={cn("flex gap-1.5 min-w-0 items-center", className)}>
      <span
        className="shrink-0 inline-flex items-center gap-1 px-1.5 py-px text-[11px] font-medium text-primary-text bg-primary/10 rounded-full leading-normal whitespace-nowrap"
        title="AI search confidence that this trace contains a matching step"
      >
        <Sparkles className="size-3" />
        {Math.round(confidence * 100)}%
      </span>
      <span className="whitespace-normal break-words text-xs line-clamp-2 text-secondary-foreground">
        {step ?? <span className="text-muted-foreground">Matching step hidden</span>}
      </span>
    </span>
  );
}

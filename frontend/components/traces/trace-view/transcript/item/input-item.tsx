import { ArrowRight } from "lucide-react";
import { memo } from "react";

import { CollapsedTextWithMore } from "@/components/traces/trace-view/transcript/collapsed-text-with-more";
import { cn, formatTimestampWithSeconds } from "@/lib/utils.ts";

interface InputItemProps {
  text: string | null;
  isLoading: boolean;
  inGroup?: boolean;
  className?: string;
  startTime?: string;
  /** Opens the message in its span. */
  onClick?: () => void;
}

function InputItemInner({ text, inGroup, className, startTime, onClick }: InputItemProps) {
  if (!text) return null;

  return (
    <div className="flex">
      <div
        className={cn(
          "flex flex-col flex-1 min-w-0 py-2 pr-2 border-l-4 border-l-transparent gap-1 bg-blue-400/5",
          {
            "bg-transparent": inGroup,
            "cursor-pointer transition-colors hover:bg-emphasis-1": onClick,
          },
          "pl-1",
          className
        )}
        onClick={onClick}
      >
        <div className="flex gap-2 items-center min-w-0">
          <div className="flex items-center justify-center z-10 rounded shrink-0 bg-blue-400/70 w-5 h-5 min-w-5 min-h-5">
            <ArrowRight size={14} className="text-white" />
          </div>
          <span className="font-medium text-sm whitespace-nowrap shrink-0">Input</span>
          {startTime && (
            <time dateTime={startTime} className="ml-auto shrink-0 text-xs text-muted-foreground">
              {formatTimestampWithSeconds(startTime)}
            </time>
          )}
        </div>
        <div className="pl-7">
          <CollapsedTextWithMore text={text} lineHeight={17} />
        </div>
      </div>
    </div>
  );
}

export const InputItem = memo(InputItemInner);

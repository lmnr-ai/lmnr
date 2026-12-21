"use client";

import { X } from "lucide-react";
import { type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

/** The remove-field button's width, so a value's X sits in the same column. */
export const RemoveColumn = ({ children }: { children?: ReactNode }) => (
  <div className="flex w-[30px] shrink-0 justify-center">{children}</div>
);

/** The type picker's width plus the gap after it: a value's content starts under the field's name. */
export const VALUE_INDENT = "pl-[62px]";

/** One value of a choice field: its content and an optional remove button. The "Add option" row passes no remove. */
export default function ValueRow({
  children,
  removeLabel,
  onRemove,
  indent = true,
}: {
  children: ReactNode;
  removeLabel?: string;
  onRemove?: () => void;
  /** Off for a score, whose level number fills the indent. */
  indent?: boolean;
}) {
  return (
    <div className="flex min-h-7 items-center gap-2">
      <div className={cn("flex min-w-0 flex-1 items-center gap-3", indent && VALUE_INDENT)}>{children}</div>
      <RemoveColumn>
        {onRemove && (
          <Button aria-label={removeLabel} type="button" variant="ghost" className="px-2" onClick={onRemove}>
            <X className="w-3.5 h-3.5" />
          </Button>
        )}
      </RemoveColumn>
    </div>
  );
}

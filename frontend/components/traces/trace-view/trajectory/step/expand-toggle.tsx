import { ChevronRight } from "lucide-react";
import { type ReactNode } from "react";

import { cn } from "@/lib/utils";

interface ExpandIconProps {
  open: boolean;
  label: string;
  children?: ReactNode;
}

/**
 * A row's icon that turns into a chevron while the row (`group/row`) is hovered, and stays one while open; a row
 * without an icon has the chevron alone. The row toggles on click, which includes this button's: it is here for the
 * keyboard.
 */
export default function ExpandIcon({ open, label, children }: ExpandIconProps) {
  return (
    <button type="button" aria-expanded={open} aria-label={label} className="group/toggle relative h-5 w-4 shrink-0">
      <span
        className={cn(
          "flex h-5 items-center transition-opacity group-focus-visible/toggle:opacity-0",
          open ? "opacity-0" : "group-hover/row:opacity-0"
        )}
      >
        {children}
      </span>
      <span
        className={cn(
          "absolute inset-0 flex items-center justify-center transition group-hover/row:text-foreground group-hover/row:opacity-100 group-focus-visible/toggle:opacity-100",
          open ? "text-foreground" : "text-muted-foreground",
          !open && children && "opacity-0"
        )}
      >
        <ChevronRight size={13} className={cn("transition-transform", open && "rotate-90")} />
      </span>
    </button>
  );
}

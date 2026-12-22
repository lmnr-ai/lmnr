import { type ReactNode, type Ref } from "react";

import ExpandIcon from "@/components/traces/trace-view/trajectory/step/expand-toggle";
import { cn } from "@/lib/utils";

interface DisclosureRowProps {
  /** Turns into a chevron while hovered or open. */
  icon: ReactNode;
  /** What opening shows, e.g. "output", for the toggle's label. */
  label: string;
  open: boolean;
  onToggle: () => void;
  selected?: boolean;
  /** The title line, left to right; `stats` sits at its end. Without one, the opened part takes its place. */
  title: ReactNode;
  stats?: ReactNode;
  titleRef?: Ref<HTMLDivElement>;
  children?: ReactNode;
}

/** A one-line row of a step that opens in place, like the rows of a message in the span view. */
export default function DisclosureRow({
  icon,
  label,
  open,
  onToggle,
  selected = false,
  title,
  stats,
  titleRef,
  children,
}: DisclosureRowProps) {
  return (
    <div
      onClick={onToggle}
      className={cn(
        "group/row flex cursor-pointer gap-2 border-t px-3 py-1.5 transition-colors",
        // An opened row holds text to read, which must not change shade under the pointer.
        !open && "hover:bg-foreground/[0.04]",
        selected && "bg-primary/10"
      )}
    >
      <ExpandIcon open={open} label={`${open ? "Hide" : "Show"} ${label}`}>
        {icon}
      </ExpandIcon>
      <div className={cn("flex min-w-0 flex-1 flex-col", title && "gap-1")}>
        <div ref={titleRef} className={cn("flex min-w-0 items-center gap-2", title && "h-5")}>
          {title}
          {stats && <div className="ml-auto flex shrink-0 items-center gap-2.5 text-muted-foreground">{stats}</div>}
        </div>
        {children && (
          // Clicks stay in the opened part, so its text can be selected without closing it.
          <div onClick={(event) => event.stopPropagation()} className="cursor-text">
            {children}
          </div>
        )}
      </div>
    </div>
  );
}

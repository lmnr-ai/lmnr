import { type MouseEvent, type ReactNode } from "react";

import ExpandIcon from "@/components/traces/trace-view/trajectory/step/expand-toggle";
import { cn } from "@/lib/utils";

interface DisclosureRowProps {
  /** Turns into a chevron while hovered or open; without one, the chevron always shows. */
  icon?: ReactNode;
  /** What opening shows, e.g. "output", for the toggle's label. */
  label: string;
  open: boolean;
  onToggle: () => void;
  selected?: boolean;
  /** The title line, left to right; `stats` sits at its end. Without one, the opened part takes its place. */
  title: ReactNode;
  stats?: ReactNode;
  children?: ReactNode;
}

/** Clicks meant for the text: a link or button in it, or one so long that it has its "Show less". */
const isForText = ({ target, currentTarget }: MouseEvent<HTMLElement>) =>
  !!(target as Element).closest("a, button") || !!currentTarget.querySelector("button[aria-expanded=true]");

/** A one-line row of a step that opens in place, like the rows of a message in the span view. */
export default function DisclosureRow({
  icon,
  label,
  open,
  onToggle,
  selected = false,
  title,
  stats,
  children,
}: DisclosureRowProps) {
  return (
    <div
      data-fold-row
      onClick={(event) => {
        // A drag that selected text ends in a click too, wherever in the row that is. The arrow's own always count.
        if ((event.target as Element).closest("button") || !window.getSelection()?.toString()) onToggle();
      }}
      className={cn(
        // The icons have room of their own, so they start where the model's name above does.
        "group/row flex cursor-pointer gap-1.5 border-t py-1.5 pl-2 pr-3 transition-colors",
        // An opened row holds text to read, which must not change shade under the pointer.
        !open && "hover:bg-foreground/[0.04]",
        selected && "bg-primary/10"
      )}
    >
      <ExpandIcon open={open} label={`${open ? "Hide" : "Show"} ${label}`}>
        {icon}
      </ExpandIcon>
      <div className={cn("flex min-w-0 flex-1 flex-col", title && "gap-1")}>
        <div className={cn("flex min-w-0 items-center gap-2", title && "h-5")}>
          {title}
          {stats && <div className="ml-auto flex shrink-0 items-center gap-2.5 text-muted-foreground">{stats}</div>}
        </div>
        {children && (
          // Any other click is the row's, unless the title line is still there for it.
          <div
            onClick={(event) => {
              if ((open && title) || isForText(event)) event.stopPropagation();
            }}
            className={cn(open && title && "cursor-text")}
          >
            {children}
          </div>
        )}
      </div>
    </div>
  );
}

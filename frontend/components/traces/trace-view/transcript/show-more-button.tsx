import { ChevronDown, ChevronUp } from "lucide-react";
import { type MouseEvent } from "react";
import { flushSync } from "react-dom";

import { cn } from "@/lib/utils";

interface ShowMoreButtonProps {
  expanded: boolean;
  onToggle: () => void;
}

// Clear of a header pinned to the top of the list.
export const PINNED_HEIGHT = 34;

// Neutral: orange is for the selected step, which this must also show on. An inset shadow lies over any background.
const FLASH = "inset 0 0 0 9999px color-mix(in oklab, var(--color-foreground) 12%, transparent)";
const flash = (row: HTMLElement) =>
  row.animate(
    [{ boxShadow: FLASH }, { boxShadow: FLASH, offset: 0.4 }, { boxShadow: "inset 0 0 0 9999px transparent" }],
    { duration: 1500, easing: "ease-out" }
  );

/** What an opened text is a part of and folds into, marked `data-fold-row`: a tool's row, a message's bubble. */
export const foldRowOf = (element: Element | null) => element?.closest<HTMLElement>("[data-fold-row]");

export const scrollerOf = (element: Element) => {
  let node = element.parentElement;
  while (node && !(/auto|scroll/.test(getComputedStyle(node).overflowY) && node.scrollHeight > node.clientHeight)) {
    node = node.parentElement;
  }
  return node ?? document.documentElement;
};

/** Unfolds a long text, and folds it again from anywhere in it: it stays on screen while the text is open. */
export default function ShowMoreButton({ expanded, onToggle }: ShowMoreButtonProps) {
  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    if (!expanded) {
      onToggle();
      return;
    }
    // What is on screen of the row stays where it is: its end, with all that follows it, or else its start. With neither,
    // the start comes to the top. Scrolled in the same frame, before a virtual list re-measures the row, or the list
    // would be left past it and unmount it.
    const button = event.currentTarget;
    const scroller = scrollerOf(button);
    const row = foldRowOf(button) ?? button;
    const before = row.getBoundingClientRect();
    const height = scroller.scrollHeight;
    flushSync(onToggle);
    if (!row.isConnected) return;
    const after = row.getBoundingClientRect();
    const view = scroller.getBoundingClientRect();
    const minTop = view.top + PINNED_HEIGHT;
    const isStartSeen = before.top >= minTop;
    const isEndSeen = before.bottom <= view.bottom;
    const move = isEndSeen ? after.bottom - before.bottom : after.top - Math.max(before.top, minTop);
    // No further than the list will reach once it knows of the shorter row, or it would jump back.
    const maxScroll = height - (before.height - after.height) - scroller.clientHeight;
    scroller.scrollTop = Math.min(scroller.scrollTop + move, maxScroll);
    if (row !== button && !isStartSeen) flash(row);
  };

  return (
    <button
      type="button"
      aria-expanded={expanded}
      className={cn(
        "mt-1 flex h-6 w-fit cursor-pointer items-center gap-1 rounded-md px-1.5 text-xs text-muted-foreground transition-colors hover:bg-emphasis-2 hover:text-foreground",
        expanded && "sticky bottom-2 border bg-surface-up-3 text-secondary-foreground shadow-sm hover:bg-surface-up-4"
      )}
      onClick={handleClick}
    >
      {expanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
      {expanded ? "Show less" : "Show more"}
    </button>
  );
}

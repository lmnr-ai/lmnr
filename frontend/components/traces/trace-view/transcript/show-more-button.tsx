import { ChevronDown, ChevronUp } from "lucide-react";
import { type MouseEvent, type RefObject } from "react";
import { flushSync } from "react-dom";

import { cn } from "@/lib/utils";

interface ShowMoreButtonProps {
  expanded: boolean;
  /** What is left of the text once folded, when the button goes away with it, e.g. a row's title line. */
  foldedRef?: RefObject<HTMLElement | null>;
  onToggle: () => void;
}

const scrollerOf = (element: Element) => {
  let node = element.parentElement;
  while (node && !(/auto|scroll/.test(getComputedStyle(node).overflowY) && node.scrollHeight > node.clientHeight)) {
    node = node.parentElement;
  }
  return node ?? document.scrollingElement;
};

/** Unfolds a long text, and folds it again from anywhere in it: it stays on screen while the text is open. */
export default function ShowMoreButton({ expanded, foldedRef, onToggle }: ShowMoreButtonProps) {
  const handleClick = (event: MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    if (!expanded) {
      onToggle();
      return;
    }
    // Folds towards the pointer: the button, and all that follows the text, keep their place on screen. Scrolled in the
    // same frame, before a virtual list re-measures the row, or the list would be left past it and unmount it.
    const button = event.currentTarget;
    const scroller = scrollerOf(button);
    const top = button.getBoundingClientRect().top;
    flushSync(onToggle);
    const folded = button.isConnected ? button : foldedRef?.current;
    if (scroller && folded) scroller.scrollTop += folded.getBoundingClientRect().top - top;
  };

  return (
    <button
      type="button"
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

import { type RefObject, useEffect, useState } from "react";

import ShowMoreButton, { PINNED_HEIGHT, scrollerOf } from "@/components/traces/trace-view/transcript/show-more-button";

interface ShowLessProps {
  /** The opened row, which has an arrow to close it at its start. */
  rowRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}

/**
 * Closes an opened row while its arrow is out of reach: scrolled past, in a row taller than the list. The row's end is
 * below the screen when that starts or stops being so, which hides the button's coming and going.
 */
export default function ShowLess({ rowRef, onClose }: ShowLessProps) {
  const [isOutOfReach, setIsOutOfReach] = useState(false);

  useEffect(() => {
    const row = rowRef.current;
    if (!row) return;
    const update = () => {
      const { top, height } = row.getBoundingClientRect();
      const view = scrollerOf(row).getBoundingClientRect();
      setIsOutOfReach(height > view.height && top < view.top + PINNED_HEIGHT);
    };
    // The row grows as its content loads, which may be what makes the list scroll.
    const observer = new ResizeObserver(update);
    observer.observe(row);
    // Captured: scrolling does not bubble.
    document.addEventListener("scroll", update, { capture: true, passive: true });
    return () => {
      observer.disconnect();
      document.removeEventListener("scroll", update, { capture: true });
    };
  }, [rowRef]);

  return isOutOfReach && <ShowMoreButton expanded rowRef={rowRef} onToggle={onClose} />;
}

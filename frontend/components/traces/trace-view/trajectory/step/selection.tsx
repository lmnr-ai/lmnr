import { cn } from "@/lib/utils";

/**
 * Marks one part of the selected step: a thicker left edge that thins out into the card's corners. A step may span
 * several rows of the list, so only the parts at its `starts` and `ends` have corners.
 */
export default function Selection({ starts, ends }: { starts: boolean; ends: boolean }) {
  return (
    <span
      className={cn(
        // Over the card's own border.
        "pointer-events-none absolute -inset-x-px inset-y-0 z-10 border-l-2 border-primary",
        starts && "-top-px rounded-t-lg",
        ends && "-bottom-px rounded-b-lg"
      )}
    />
  );
}

import { type ReactNode } from "react";

import { type BlockSliceInfo } from "@/components/traces/trace-view/trajectory/build-steps";
import { ElevatedSurface } from "@/components/ui/surface";
import { cn } from "@/lib/utils";

// Laid over the card's surface, which stays opaque: a pinned subagent header sits over the rows that scroll under it.
const CARD = "border-x bg-linear-to-b";
const FILL = "from-white/70 to-white/70 dark:from-black/12 dark:to-black/12";
// In light, mixed into the fill: on the bare surface the tint looks grey.
const SELECTED_FILL =
  "from-[color-mix(in_oklab,var(--color-primary)_9%,rgb(255_255_255/0.7))] to-[color-mix(in_oklab,var(--color-primary)_9%,rgb(255_255_255/0.7))] dark:from-primary/6 dark:to-primary/6";

interface BlockSliceProps {
  slice?: BlockSliceInfo;
  /** The selected span is somewhere in the block, maybe in another of its rows. */
  selected: boolean;
  /** In an expanded subagent, on the card of the step that started it. */
  inSubagent?: boolean;
  /** An expanded subagent, whose steps go on inside the card (`ParentCard`). */
  expanded?: boolean;
  children: ReactNode;
}

/** One row's part of a step's card. Parts touch, so a step that spans several rows of the list reads as one card. */
export default function BlockSlice({
  slice,
  selected,
  inSubagent = false,
  expanded = false,
  children,
}: BlockSliceProps) {
  const starts = slice?.starts ?? true;
  const ends = !expanded && (slice?.ends ?? true);
  return (
    <ElevatedSurface
      offset={inSubagent ? 2 : 1}
      data-block={slice?.key}
      className={cn(
        // Clipped to the corners, not hidden: that would unstick "Show less" inside.
        "relative flex flex-col overflow-clip",
        CARD,
        selected ? SELECTED_FILL : FILL,
        starts && "rounded-t-lg border-t",
        ends && "rounded-b-lg border-b"
      )}
    >
      {children}
    </ElevatedSurface>
  );
}

interface ParentCardProps {
  slice?: BlockSliceInfo;
  isLast: boolean;
}

/** The card behind an expanded subagent's steps: they are part of the step that started the subagent. */
export function ParentCard({ slice, isLast }: ParentCardProps) {
  const ends = isLast && !!slice?.ends;
  return <ElevatedSurface className={cn("absolute inset-0", CARD, FILL, ends && "rounded-b-lg border-b")} />;
}

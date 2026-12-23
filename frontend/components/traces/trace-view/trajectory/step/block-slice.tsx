import { type ReactNode } from "react";

import { type BlockSliceInfo } from "@/components/traces/trace-view/trajectory/build-steps";
import { ElevatedSurface } from "@/components/ui/surface";
import { cn } from "@/lib/utils";

// The fill and outline of a message in the span view. Opaque: a pinned subagent header sits over the rows that scroll
// under it.
const CARD = "border-x bg-linear-to-b from-emphasis-1 to-emphasis-1 dark:from-transparent dark:to-transparent";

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
        selected && "from-primary/9 to-primary/9 dark:from-primary/6 dark:to-primary/6",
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
  return <ElevatedSurface className={cn("absolute inset-0", CARD, ends && "rounded-b-lg border-b")} />;
}

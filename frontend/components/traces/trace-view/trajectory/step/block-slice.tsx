import { type ReactNode } from "react";

import { type BlockSliceInfo } from "@/components/traces/trace-view/trajectory/build-steps";
import Selection from "@/components/traces/trace-view/trajectory/step/selection";
import { cn } from "@/lib/utils";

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
  const starts = !slice || slice.starts;
  const ends = !slice || (slice.ends && !expanded);
  return (
    <div
      data-block={slice?.key}
      className={cn(
        "relative flex flex-col border-x",
        inSubagent ? "bg-(--trajectory-card-nested)" : "bg-(--trajectory-card)",
        starts && "rounded-t-lg border-t",
        ends && "rounded-b-lg border-b"
      )}
    >
      {selected && <Selection starts={starts} ends={ends} />}
      {children}
    </div>
  );
}

interface ParentCardProps {
  slice?: BlockSliceInfo;
  isLast: boolean;
  /** The selected span is in the step that started the subagent. */
  selected: boolean;
}

/** The card behind an expanded subagent's steps: they are part of the step that started the subagent. */
export function ParentCard({ slice, isLast, selected }: ParentCardProps) {
  const ends = isLast && !!slice?.ends;
  return (
    <div
      className={cn("absolute inset-x-1 inset-y-0 border-x bg-(--trajectory-card)", ends && "rounded-b-lg border-b")}
    >
      {selected && <Selection starts={false} ends={ends} />}
    </div>
  );
}

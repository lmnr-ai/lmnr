import { type RefObject, useLayoutEffect, useState } from "react";

/** Horizontal gap between cluster items, in px. The cell applies it as `columnGap` so layout and measurement agree. */
export const CLUSTER_GAP = 12;
const MAX_LINES = 2;

/** Lines a flex-wrap row needs for these widths (each clamped to the row, since an over-wide chip truncates). */
function linesNeeded(widths: number[], rowWidth: number): number {
  let lines = 1;
  let used = 0;
  for (const raw of widths) {
    const w = Math.min(raw, rowWidth);
    if (used > 0 && used + CLUSTER_GAP + w > rowWidth) {
      lines += 1;
      used = w;
    } else {
      used += (used > 0 ? CLUSTER_GAP : 0) + w;
    }
  }
  return lines;
}

/**
 * How many chips fit in two wrapped lines, leaving room for the `+N` chip when some are cut. `measureRef`
 * holds every chip (unclipped, nowrap) followed by a `+N` chip as its last child; re-measured on resize.
 */
export function useVisibleCount(
  containerRef: RefObject<HTMLElement | null>,
  measureRef: RefObject<HTMLElement | null>,
  total: number
): number {
  const [visible, setVisible] = useState(total);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const measure = measureRef.current;
    if (!container || !measure) return;

    const compute = () => {
      const rowWidth = container.clientWidth;
      const children = Array.from(measure.children) as HTMLElement[];
      const chipWidths = children.slice(0, total).map((el) => el.offsetWidth);
      const overflowWidth = children[total]?.offsetWidth ?? 0;
      if (rowWidth === 0) return;

      if (linesNeeded(chipWidths, rowWidth) <= MAX_LINES) return setVisible(total);
      for (let k = total - 1; k >= 1; k--) {
        if (linesNeeded([...chipWidths.slice(0, k), overflowWidth], rowWidth) <= MAX_LINES) return setVisible(k);
      }
      setVisible(1);
    };

    compute();
    const observer = new ResizeObserver(compute);
    observer.observe(container);
    return () => observer.disconnect();
  }, [containerRef, measureRef, total]);

  return Math.min(visible, total);
}

import { defaultRangeExtractor, type Range } from "@tanstack/react-virtual";
import { useCallback, useMemo, useRef } from "react";

/**
 * Pins an expanded subagent group's header while any of its rows is on screen: the header stays rendered (the range
 * extractor keeps it) and the list positions it `sticky` while `isActiveSticky(index)`. Once the group's last row
 * scrolls past, the header un-sticks.
 */
export const useStickyGroupRange = <Row>(
  rows: Row[],
  isExpandedHeader: (row: Row) => boolean,
  isGroupChild: (row: Row) => boolean
) => {
  const stickyIndexes = useMemo(
    () => rows.flatMap((row, index) => (isExpandedHeader(row) ? [index] : [])),
    [rows, isExpandedHeader]
  );

  const activeStickyIndexRef = useRef<number | null>(null);
  const isActiveSticky = useCallback((index: number) => activeStickyIndexRef.current === index, []);

  const rangeExtractor = useCallback(
    (range: Range) => {
      if (stickyIndexes.length === 0) {
        activeStickyIndexRef.current = null;
        return defaultRangeExtractor(range);
      }
      // The latest expanded header at or above the viewport start, while its group's rows are still in view.
      let active: number | null = null;
      for (let i = stickyIndexes.length - 1; i >= 0; i--) {
        const headerIdx = stickyIndexes[i];
        if (range.startIndex < headerIdx) continue;
        let lastIdx = headerIdx;
        while (lastIdx + 1 < rows.length && isGroupChild(rows[lastIdx + 1])) lastIdx++;
        if (range.startIndex <= lastIdx) active = headerIdx;
        break;
      }
      activeStickyIndexRef.current = active;
      const next = new Set([...(active !== null ? [active] : []), ...defaultRangeExtractor(range)]);
      return [...next].sort((a, b) => a - b);
    },
    [stickyIndexes, rows, isGroupChild]
  );

  return { rangeExtractor, isActiveSticky };
};

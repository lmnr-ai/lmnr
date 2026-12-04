import { useCallback, useRef, useState } from "react";

/** A callback ref and the width of the element it is attached to. */
export const useElementWidth = (): [(node: HTMLElement | null) => void, number | null] => {
  const [width, setWidth] = useState<number | null>(null);
  const observer = useRef<ResizeObserver | null>(null);

  const ref = useCallback((node: HTMLElement | null) => {
    observer.current?.disconnect();
    observer.current = null;
    if (!node) return;
    observer.current = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.current.observe(node);
  }, []);

  return [ref, width];
};

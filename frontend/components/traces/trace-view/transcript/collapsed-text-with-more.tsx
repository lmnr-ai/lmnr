import { type CSSProperties, type ReactNode, type RefObject, useLayoutEffect, useRef, useState } from "react";

import Markdown from "@/components/traces/trace-view/transcript/markdown";
import ShowMoreButton from "@/components/traces/trace-view/transcript/show-more-button";
import { cn } from "@/lib/utils";

interface CollapsedTextWithMoreProps {
  text: string;
  lineHeight: number;
  maxLines?: number;
  className?: string;
  /** Show the text as written (tool output, code) instead of rendering it as markdown. */
  plain?: boolean;
  /** Whether the text is open, when the caller keeps track of it. */
  expanded?: boolean;
  onToggle?: () => void;
  /** What the text is a part of, for `ShowMoreButton`. */
  rowRef?: RefObject<HTMLElement | null>;
  /** Shown in place of `text` once open, when `text` is only a part of it. */
  fullText?: ReactNode;
}

export function CollapsedTextWithMore({
  text,
  lineHeight,
  maxLines = 4,
  className,
  plain = false,
  expanded,
  onToggle,
  rowRef,
  fullText,
}: CollapsedTextWithMoreProps) {
  const [ownExpanded, setOwnExpanded] = useState(false);
  const isExpanded = expanded ?? ownExpanded;
  const toggleExpanded = onToggle ?? (() => setOwnExpanded(!ownExpanded));
  // Text that mounts open was opened before a virtual list unmounted it, so it did overflow.
  const [isOverflowing, setIsOverflowing] = useState(isExpanded);
  const contentRef = useRef<HTMLDivElement>(null);

  // Rendered markdown can lay out asynchronously (fonts, mermaid, etc.), so
  // re-measure on every content change rather than only once on mount.
  useLayoutEffect(() => {
    const el = contentRef.current;
    // Open text never overflows. What it did while folded still holds, and keeps the button in place as it folds.
    if (!el || isExpanded) return;

    const measure = () => setIsOverflowing(el.scrollHeight > el.clientHeight + 1);
    measure();

    const resizeObserver = new ResizeObserver(measure);
    resizeObserver.observe(el);
    return () => resizeObserver.disconnect();
  }, [text, maxLines, isExpanded]);

  // Whole lines with an ellipsis; the height cap covers blocks line-clamp counts no lines in (code block wrappers).
  const collapsedStyle: CSSProperties = {
    display: "-webkit-box",
    WebkitBoxOrient: "vertical",
    WebkitLineClamp: maxLines,
    maxHeight: (lineHeight + 4) * maxLines * 2,
  };

  return (
    <div className={cn("text-[13px] text-secondary-foreground/95 break-words", className)}>
      <div ref={contentRef} className="overflow-hidden" style={isExpanded ? undefined : collapsedStyle}>
        {isExpanded && fullText ? (
          fullText
        ) : plain ? (
          <div className="whitespace-pre-wrap font-mono text-xs" style={{ lineHeight: `${lineHeight + 4}px` }}>
            {text}
          </div>
        ) : (
          <Markdown output={text} className="text-inherit [&_*]:!text-[13px]" contentClassName="pb-0" />
        )}
      </div>
      {(isOverflowing || isExpanded || !!fullText) && (
        <ShowMoreButton expanded={isExpanded} rowRef={rowRef} onToggle={toggleExpanded} />
      )}
    </div>
  );
}

import { ChevronDown, ChevronUp } from "lucide-react";
import { type CSSProperties, useLayoutEffect, useRef, useState } from "react";

import Markdown from "@/components/traces/trace-view/transcript/markdown";
import { cn } from "@/lib/utils";

interface CollapsedTextWithMoreProps {
  text: string;
  lineHeight: number;
  maxLines?: number;
  className?: string;
  /** Show the text as written (tool output, code) instead of rendering it as markdown. */
  plain?: boolean;
}

export function CollapsedTextWithMore({
  text,
  lineHeight,
  maxLines = 4,
  className,
  plain = false,
}: CollapsedTextWithMoreProps) {
  const [isExpanded, setIsExpanded] = useState(false);
  const [isOverflowing, setIsOverflowing] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  // Rendered markdown can lay out asynchronously (fonts, mermaid, etc.), so
  // re-measure on every content change rather than only once on mount.
  useLayoutEffect(() => {
    const el = contentRef.current;
    if (!el) return;

    const measure = () => setIsOverflowing(el.scrollHeight > el.clientHeight + 1);
    measure();

    const resizeObserver = new ResizeObserver(measure);
    resizeObserver.observe(el);
    return () => resizeObserver.disconnect();
  }, [text, maxLines]);

  // Whole lines with an ellipsis; the height cap covers blocks line-clamp counts no lines in (code block wrappers).
  const collapsedStyle: CSSProperties = {
    display: "-webkit-box",
    WebkitBoxOrient: "vertical",
    WebkitLineClamp: maxLines,
    maxHeight: (lineHeight + 4) * maxLines * 2,
  };

  return (
    <div ref={rootRef} className={cn("text-[13px] text-secondary-foreground/95 break-words", className)}>
      <div ref={contentRef} className="overflow-hidden" style={isExpanded ? undefined : collapsedStyle}>
        {plain ? (
          <div className="whitespace-pre-wrap font-mono text-xs" style={{ lineHeight: `${lineHeight + 4}px` }}>
            {text}
          </div>
        ) : (
          <Markdown output={text} className="text-inherit [&_*]:!text-[13px]" contentClassName="pb-0" />
        )}
      </div>
      {(isOverflowing || isExpanded) && (
        <button
          className={cn(
            "mt-1 flex h-6 cursor-pointer items-center gap-1 rounded-md px-1.5 text-xs text-muted-foreground transition-colors hover:bg-emphasis-2 hover:text-foreground",
            // Stays on screen while a long message is open, so it can be closed from anywhere in it.
            isExpanded &&
              "sticky bottom-2 border bg-surface-up-3 text-secondary-foreground shadow-sm hover:bg-surface-up-4"
          )}
          onClick={(e) => {
            e.stopPropagation();
            if (isExpanded) {
              // Two frames: after the list re-measures the shorter row, bring its top back into view.
              requestAnimationFrame(() =>
                requestAnimationFrame(() => rootRef.current?.scrollIntoView({ block: "nearest" }))
              );
            }
            setIsExpanded((v) => !v);
          }}
        >
          {isExpanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
          {isExpanded ? "Show less" : "Show more"}
        </button>
      )}
    </div>
  );
}

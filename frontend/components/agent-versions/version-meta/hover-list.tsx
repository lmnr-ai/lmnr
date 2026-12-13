import { type ReactNode } from "react";

import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";

/** Items past this many collapse into a count. */
const SHOWN_ITEMS = 5;

/** Hovering `children` lists `items` under a `title`. */
export default function HoverList({ title, items, children }: { title: string; items: string[]; children: ReactNode }) {
  const hidden = items.length - SHOWN_ITEMS;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{children}</TooltipTrigger>
      <TooltipContent side="bottom" align="start" className="flex flex-col gap-0.5 text-xs">
        <span className="font-medium">{title}</span>
        {items.slice(0, SHOWN_ITEMS).map((item) => (
          <span key={item} className="font-mono text-muted-foreground">
            {item}
          </span>
        ))}
        {hidden > 0 && <span className="text-muted-foreground">+{hidden} more</span>}
      </TooltipContent>
    </Tooltip>
  );
}

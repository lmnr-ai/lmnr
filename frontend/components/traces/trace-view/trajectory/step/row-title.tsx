import { type ReactNode } from "react";

import { cn } from "@/lib/utils";

/** What a row is: the model, the tool or the subagent's task, all in one style. */
export default function RowTitle({ className, children }: { className?: string; children: ReactNode }) {
  return <span className={cn("min-w-0 truncate text-[13px] text-foreground", className)}>{children}</span>;
}

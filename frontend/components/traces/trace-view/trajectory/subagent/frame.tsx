import { type ReactNode } from "react";

import { cn } from "@/lib/utils";

/** One step of an expanded subagent, on a guide line under its row; the last one leaves some room below. */
export default function SubagentFrame({ isLast = false, children }: { isLast?: boolean; children: ReactNode }) {
  return <div className={cn("border-l-2 border-foreground/10", isLast && "pb-2")}>{children}</div>;
}

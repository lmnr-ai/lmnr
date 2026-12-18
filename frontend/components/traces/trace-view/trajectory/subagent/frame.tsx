import { type ReactNode } from "react";

import { cn } from "@/lib/utils";

/** One step of an expanded subagent, inside its panel; the last one closes the panel with some room below. */
export default function SubagentFrame({ isLast = false, children }: { isLast?: boolean; children: ReactNode }) {
  return <div className={cn("mr-2.5 bg-emphasis-1", isLast && "rounded-b-xl pb-3")}>{children}</div>;
}

"use client";

import { type ReactNode } from "react";

import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";

import { ROLE_LOCK_LABEL, type RoleLock } from "./types";

interface RoleLockedProps {
  // Null renders the children untouched, so callers can pass a computed lock.
  lock: RoleLock | null;
  children: ReactNode;
  side?: "top" | "right" | "bottom" | "left";
  className?: string;
}

// The children must render themselves disabled. A disabled control can swallow pointer
// events, so the tooltip anchors on a focusable wrapper and the children ignore the pointer.
export default function RoleLocked({ lock, children, side = "bottom", className }: RoleLockedProps) {
  if (!lock) return <>{children}</>;

  return (
    <TooltipProvider delayDuration={0}>
      <Tooltip>
        <TooltipTrigger asChild>
          <span tabIndex={0} className={cn("inline-flex cursor-not-allowed [&>*]:pointer-events-none", className)}>
            {children}
          </span>
        </TooltipTrigger>
        <TooltipContent side={side}>{ROLE_LOCK_LABEL[lock]}</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

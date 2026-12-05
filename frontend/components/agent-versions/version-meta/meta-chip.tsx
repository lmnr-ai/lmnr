import { type ComponentPropsWithoutRef, forwardRef } from "react";

import { cn } from "@/lib/utils";

const MetaChip = forwardRef<HTMLSpanElement, ComponentPropsWithoutRef<"span">>(({ className, ...props }, ref) => (
  <span
    ref={ref}
    className={cn(
      "flex h-5 max-w-56 items-center gap-1 rounded-md border bg-emphasis-0.5 px-1.5 text-[11px] text-muted-foreground",
      className
    )}
    {...props}
  />
));
MetaChip.displayName = "MetaChip";

export default MetaChip;

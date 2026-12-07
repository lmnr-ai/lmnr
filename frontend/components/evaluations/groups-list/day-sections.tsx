import { ChevronRight } from "lucide-react";
import { useMemo, useState } from "react";

import { cn } from "@/lib/utils";

import GroupTree, { type GroupTreeContext } from "./group-tree";
import { buildGroupTree, type DaySection, formatDayLabel, type GroupTreeOptions } from "./tree";

const DAYS_PAGE_SIZE = 7;

type Props = {
  sections: DaySection[];
  treeOptions: GroupTreeOptions;
  selectedDay: string | null;
  ctx: Omit<GroupTreeContext, "sectionKey" | "day">;
};

const DaySections = ({ sections, treeOptions, selectedDay, ctx }: Props) => {
  const [pageCount, setPageCount] = useState(1);

  // Always reach far enough to show the selected day (e.g. opened from a shared link).
  const selectedIndex = selectedDay ? sections.findIndex((s) => s.day === selectedDay) : -1;
  const visibleCount = Math.max(pageCount * DAYS_PAGE_SIZE, selectedIndex + 1);
  const visible = useMemo(
    () => sections.slice(0, visibleCount).map((s) => ({ ...s, tree: buildGroupTree(s.items, treeOptions) })),
    [sections, visibleCount, treeOptions]
  );
  const remaining = sections.length - visible.length;

  return (
    <div className="flex flex-col gap-3">
      {visible.map((section) => {
        const sectionKey = `day:${section.day}`;
        const expanded = ctx.isExpanded(sectionKey);
        return (
          <section key={section.day} className="flex flex-col gap-px">
            <button
              type="button"
              onClick={() => ctx.onToggle(sectionKey)}
              aria-expanded={expanded}
              className="group flex items-center gap-1 px-2 py-0.5 text-left text-xs font-medium text-muted-foreground hover:text-foreground"
            >
              <span className="truncate">{formatDayLabel(section.day)}</span>
              <ChevronRight
                className={cn(
                  "size-3 shrink-0 opacity-0 transition-transform group-hover:opacity-100",
                  expanded && "rotate-90",
                  !expanded && "opacity-100"
                )}
              />
            </button>
            {expanded && <GroupTree nodes={section.tree} depth={0} ctx={{ ...ctx, sectionKey, day: section.day }} />}
          </section>
        );
      })}
      {remaining > 0 && (
        <button
          type="button"
          onClick={() => setPageCount(Math.ceil(visibleCount / DAYS_PAGE_SIZE) + 1)}
          className="rounded-md px-2 py-1 text-left text-xs text-muted-foreground hover:overlay-hover"
        >
          Show older ({remaining} more {remaining === 1 ? "day" : "days"})
        </button>
      )}
    </div>
  );
};

export default DaySections;

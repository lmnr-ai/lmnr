import { ChevronRight } from "lucide-react";
import { useMemo } from "react";

import { cn } from "@/lib/utils";

import GroupTree, { type GroupTreeContext } from "./group-tree";
import { buildGroupTree, type DaySection, formatDayLabel, type GroupTreeOptions, OLDER_SECTION } from "./tree";

type Props = {
  sections: DaySection[];
  treeOptions: GroupTreeOptions;
  /** From `useToday`, so Today/Yesterday labels roll over at midnight. */
  today: Date;
  ctx: Omit<GroupTreeContext, "sectionKey" | "day">;
};

const DaySections = ({ sections, treeOptions, today, ctx }: Props) => {
  const trees = useMemo(
    () => sections.map((s) => ({ ...s, tree: buildGroupTree(s.items, treeOptions) })),
    [sections, treeOptions]
  );

  return (
    <div className="flex flex-col gap-3">
      {trees.map((section) => {
        const sectionKey = `day:${section.day}`;
        const expanded = ctx.isExpanded(sectionKey);
        return (
          <section key={section.day} className="flex flex-col gap-px">
            <button
              type="button"
              onClick={() => ctx.onToggle(sectionKey)}
              aria-expanded={expanded}
              // Same gray as the app sidebar's section labels (`SidebarSectionLabel`).
              className="group flex items-center gap-1 px-2 py-1 text-left text-xs font-medium text-foreground-400"
            >
              <span className="truncate">{formatDayLabel(section.day, today)}</span>
              <ChevronRight
                className={cn(
                  "size-3 shrink-0 transition-transform",
                  expanded ? "rotate-90 opacity-0 group-hover:opacity-100" : "opacity-100"
                )}
              />
            </button>
            {expanded && (
              <GroupTree
                nodes={section.tree}
                depth={0}
                // Older merges many days, so its rows say when the group last ran.
                ctx={{ ...ctx, sectionKey, day: section.day, showTimestamp: section.day === OLDER_SECTION }}
              />
            )}
          </section>
        );
      })}
    </div>
  );
};

export default DaySections;

"use client";

import { Search } from "lucide-react";
import { useParams } from "next/navigation";
import { useCallback, useEffect, useMemo, useState } from "react";

import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import { Skeleton } from "@/components/ui/skeleton";

import DaySections from "./day-sections";
import GroupTree, { type GroupTreeContext } from "./group-tree";
import GroupsMenu from "./groups-menu";
import {
  DEFAULT_GROUPS_SIDEBAR_SETTINGS,
  useEvaluationGroups,
  useGroupFolders,
  useGroupSelection,
  useGroupsSidebarSettings,
  useToday,
} from "./hooks";
import {
  buildDaySections,
  buildGroupTree,
  dayParamToSectionKey,
  filterGroups,
  type GroupTreeOptions,
  toDayParam,
  toSectionKey,
} from "./tree";
import type { GroupsSectionBy } from "./types";

/** `day` as in the URL (see `toDayParam`). */
type Selection = { groupId: string | null; day: string | null };

export default function GroupsList() {
  const { projectId } = useParams<{ projectId: string }>();
  const today = useToday();
  const { data: groups, isLoading } = useEvaluationGroups(projectId, today);
  const [settings, updateSettings] = useGroupsSidebarSettings(projectId);
  const [nested, setNested] = useGroupFolders();
  // nuqs merges into the URL without clobbering the other query params (filters/search/view state).
  const [{ groupId, day }, setSelection] = useGroupSelection();
  const [search, setSearch] = useState("");
  const [expandedOverrides, setExpandedOverrides] = useState<Map<string, boolean>>(() => new Map());
  const isDateSectioned = settings.sectionBy === "date";

  // Folders start collapsed, except the ones holding the group selected when this sectioning was first
  // shown. Captured per sectioning: a None-mode capture has no day, so it can't reveal anything by date.
  const [landings, setLandings] = useState<Partial<Record<GroupsSectionBy, Selection>>>({});
  const landing = landings[settings.sectionBy] ?? null;
  if (!landing && groupId && (!isDateSectioned || day)) {
    setLandings((prev) => ({ ...prev, [settings.sectionBy]: { groupId, day } }));
  }

  useEffect(() => {
    if (!groups || groups.length === 0) return;
    // Defaults replace (not push) so they aren't history entries. groups[0] has the latest run,
    // so its latest day is also the latest day overall. Days past the recent ones map to `older`.
    const latestSection = (id: string) => {
      const latestDay = groups.find((g) => g.groupId === id)?.days[0]?.day;
      return latestDay ? toDayParam(toSectionKey(latestDay, today)) : null;
    };
    if (!groupId) {
      const first = groups[0].groupId;
      setSelection({ groupId: first, day: isDateSectioned ? latestSection(first) : null }, { history: "replace" });
    } else if (isDateSectioned && !day) {
      const section = latestSection(groupId);
      if (section) setSelection({ day: section }, { history: "replace" });
    } else if (!isDateSectioned && day) {
      // Unsectioned shows a group's whole history, so a leftover day (menu switch, shared link) goes.
      setSelection({ day: null }, { history: "replace" });
    }
  }, [groups, groupId, day, isDateSectioned, today, setSelection]);

  const onSelect = useCallback(
    (selectedGroupId: string, selectedDay: string | null) =>
      setSelection({ groupId: selectedGroupId, day: selectedDay && toDayParam(selectedDay) }, { history: "push" }),
    [setSelection]
  );

  const isSearching = search.trim() !== "";
  const ctx = useMemo<Omit<GroupTreeContext, "sectionKey" | "day">>(() => {
    // A day from another time zone (shared link) matches the local section it starts in; an explicit
    // old day matches the group under Older.
    const matches = (sel: Selection, id: string, d: string | null) =>
      id === sel.groupId && (!isDateSectioned || (!!sel.day && d === dayParamToSectionKey(sel.day, today)));
    return {
      isSelected: (id, d) => matches({ groupId, day }, id, d),
      isRevealed: (id, d) => !!landing && matches(landing, id, d),
      isExpanded: (key, byDefault) => isSearching || (expandedOverrides.get(key) ?? byDefault),
      setExpanded: (key, expanded) => setExpandedOverrides((prev) => new Map(prev).set(key, expanded)),
      onSelect,
    };
  }, [isDateSectioned, groupId, day, today, landing, isSearching, expandedOverrides, onSelect]);

  const filtered = useMemo(() => filterGroups(groups ?? [], search), [groups, search]);
  const treeOptions = useMemo<GroupTreeOptions>(() => ({ sortBy: settings.sortBy, nested }), [settings.sortBy, nested]);
  const sections = useMemo(
    () => (isDateSectioned ? buildDaySections(filtered, today) : []),
    [isDateSectioned, filtered, today]
  );
  const tree = useMemo(
    () => (isDateSectioned ? [] : buildGroupTree(filtered, treeOptions)),
    [isDateSectioned, filtered, treeOptions]
  );

  return (
    <div className="flex h-full w-full min-w-0 flex-col gap-2 overflow-hidden">
      <div className="flex items-center gap-1.5 pt-1 pr-1">
        <div className="relative min-w-0 flex-1">
          <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search groups"
            className="pl-7"
            aria-label="Search evaluation groups"
          />
        </div>
        <GroupsMenu
          settings={settings}
          onChange={updateSettings}
          nested={nested}
          onNestedChange={setNested}
          onReset={() => updateSettings(DEFAULT_GROUPS_SIDEBAR_SETTINGS)}
        />
      </div>
      {/* [&>div]:block! forces Radix's injected `display:table` content wrapper back to
          block so it stays viewport-width — otherwise it grows to content width and the
          group-name `truncate` never bites (text clips on the right). */}
      <ScrollArea className="min-w-0 flex-1" viewportClassName="scroll-fade-y pr-1 [&>div]:block!">
        {isLoading ? (
          <div className="flex flex-col gap-1.5 py-1">
            {[0, 1, 2, 3, 4].map((i) => (
              <Skeleton key={i} className="h-10 w-full" />
            ))}
          </div>
        ) : !groups || groups.length === 0 ? (
          <div className="px-2 py-4 text-xs text-muted-foreground">No evaluation groups yet.</div>
        ) : filtered.length === 0 ? (
          <div className="px-2 py-4 text-xs text-muted-foreground">No groups match “{search.trim()}”.</div>
        ) : (
          <div className="py-1">
            {isDateSectioned ? (
              <DaySections sections={sections} treeOptions={treeOptions} today={today} ctx={ctx} />
            ) : (
              <GroupTree nodes={tree} depth={0} ctx={{ ...ctx, sectionKey: "all", day: null }} />
            )}
          </div>
        )}
      </ScrollArea>
    </div>
  );
}

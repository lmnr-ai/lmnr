import { addDays, addHours, format, isValid, parse, parseISO, startOfDay, subMilliseconds } from "date-fns";

import { compareDaysDesc, OLDER_SECTION } from "@/lib/evaluation/days";

import type { EvaluationGroup, GroupItem, GroupsSortBy } from "./types";

/**
 * One sidebar row: a group, or a folder of path segments. A group id that is also a folder prefix
 * (`agent/support` next to `agent/support/refund`) is a group entry beside the folder, sorted on its own.
 */
export type GroupTreeNode =
  | { kind: "group"; name: string; item: GroupItem; lastEvaluationCreatedAt: string }
  | {
      kind: "folder";
      name: string;
      /** Normalized `/`-joined path of this folder; unique within one tree. */
      path: string;
      children: GroupTreeNode[];
      /** Latest run anywhere below the folder. */
      lastEvaluationCreatedAt: string;
    };

export type DaySection = {
  day: string;
  items: GroupItem[];
};

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

const byActivity = (a: { lastEvaluationCreatedAt: string }, b: { lastEvaluationCreatedAt: string }) =>
  new Date(b.lastEvaluationCreatedAt).getTime() - new Date(a.lastEvaluationCreatedAt).getTime();

// Empty segments are dropped so `a//b`, `/a/b` and `a/b/` all nest as `a` → `b`.
export const splitGroupPath = (groupId: string): string[] => {
  const segments = groupId.split("/").filter((s) => s.trim() !== "");
  return segments.length > 0 ? segments : [groupId];
};

type MutableNode = {
  name: string;
  path: string;
  /** Groups whose id resolves to exactly this path (usually 0 or 1). */
  groups: GroupItem[];
  children: Map<string, MutableNode>;
};

const newNode = (name: string, path: string): MutableNode => ({ name, path, groups: [], children: new Map() });

const latestOf = (entries: GroupTreeNode[]): string =>
  entries.reduce(
    (max, e) =>
      e.lastEvaluationCreatedAt &&
      (max === "" || new Date(e.lastEvaluationCreatedAt).getTime() > new Date(max).getTime())
        ? e.lastEvaluationCreatedAt
        : max,
    ""
  );

// Folders first, like a file explorer.
const byName = (a: GroupTreeNode, b: GroupTreeNode) =>
  (a.kind === "folder" ? 0 : 1) - (b.kind === "folder" ? 0 : 1) || collator.compare(a.name, b.name);

const finalizeLevel = (node: MutableNode, sortBy: GroupsSortBy): GroupTreeNode[] => {
  const entries: GroupTreeNode[] = [];
  for (const child of node.children.values()) {
    for (const item of child.groups) {
      // Ids that differ only in empty segments (`a//b`, `a/b`) share a path; full ids tell them apart.
      const name = child.groups.length > 1 ? item.groupId : child.name;
      entries.push({ kind: "group", name, item, lastEvaluationCreatedAt: item.lastEvaluationCreatedAt });
    }
    if (child.children.size > 0) {
      const children = finalizeLevel(child, sortBy);
      entries.push({
        kind: "folder",
        name: child.name,
        path: child.path,
        children,
        lastEvaluationCreatedAt: latestOf(children),
      });
    }
  }
  // Stable, so a prefix group stays just before its folder when they tie.
  return entries.sort(sortBy === "name" ? byName : byActivity);
};

export type GroupTreeOptions = {
  sortBy: GroupsSortBy;
  /** Nest by `/` into folders; otherwise every group is a top-level leaf named by its full id. */
  nested: boolean;
};

/** Builds the sidebar tree out of group ids. Returns the root's children. */
export const buildGroupTree = (items: GroupItem[], { sortBy, nested }: GroupTreeOptions): GroupTreeNode[] => {
  const root = newNode("", "");
  for (const item of items) {
    let node = root;
    for (const segment of nested ? splitGroupPath(item.groupId) : [item.groupId]) {
      const path = node.path ? `${node.path}/${segment}` : segment;
      let child = node.children.get(segment);
      if (!child) {
        child = newNode(segment, path);
        node.children.set(segment, child);
      }
      node = child;
    }
    node.groups.push(item);
  }
  return finalizeLevel(root, sortBy);
};

export const holdsGroup = (node: GroupTreeNode, match: (groupId: string) => boolean): boolean =>
  node.kind === "group" ? match(node.item.groupId) : node.children.some((c) => holdsGroup(c, match));

export const filterGroups = <T extends { groupId: string }>(groups: T[], search: string): T[] => {
  const query = search.trim().toLowerCase();
  if (!query) return groups;
  return groups.filter((g) => g.groupId.toLowerCase().includes(query));
};

/** Days that get their own section (today and the 2 before it); everything earlier is one "Older" section. */
export const RECENT_DAYS = 3;

const DAY_FORMAT = "yyyy-MM-dd";

const parseDay = (day: string): Date | null => {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
  const date = parse(day, DAY_FORMAT, new Date());
  return isValid(date) ? date : null;
};

export const toDayKey = (date: Date): string => format(date, DAY_FORMAT);

/** First day with its own section; earlier days are `older`. */
export const olderCutoff = (now: Date): string => toDayKey(addDays(now, -(RECENT_DAYS - 1)));

/**
 * Local midnights of the days with their own section, latest first, led by tomorrow's: it caps Today
 * where `dayRange` does, so a run past the browser's midnight (DB clock ahead) gets its own day.
 */
export const recentDayStarts = (now: Date): string[] =>
  Array.from({ length: RECENT_DAYS + 1 }, (_, i) => startOfDay(addDays(now, 1 - i)).toISOString());

/** The sidebar section a calendar day falls in: the day itself while recent, else `older`. */
export const toSectionKey = (day: string, now: Date = new Date()): string =>
  day === OLDER_SECTION || day < olderCutoff(now) ? OLDER_SECTION : day;

/** Regroups per-group day buckets into sections: one per recent day, latest first, then `older`. */
export const buildDaySections = (groups: EvaluationGroup[], now: Date = new Date()): DaySection[] => {
  const bySection = new Map<string, Map<string, GroupItem>>();
  for (const group of groups) {
    for (const d of group.days) {
      const key = toSectionKey(d.day, now);
      const items = bySection.get(key) ?? new Map<string, GroupItem>();
      const prev = items.get(group.groupId);
      items.set(group.groupId, {
        groupId: group.groupId,
        lastEvaluationCreatedAt:
          prev && prev.lastEvaluationCreatedAt > d.lastEvaluationCreatedAt
            ? prev.lastEvaluationCreatedAt
            : d.lastEvaluationCreatedAt,
        firstEvaluationCreatedAt:
          prev && prev.firstEvaluationCreatedAt < d.firstEvaluationCreatedAt
            ? prev.firstEvaluationCreatedAt
            : d.firstEvaluationCreatedAt,
        runCount: (prev?.runCount ?? 0) + d.runCount,
      });
      bySection.set(key, items);
    }
  }
  return [...bySection.entries()]
    .sort(([a], [b]) => compareDaysDesc(a, b))
    .map(([day, items]) => ({ day, items: [...items.values()] }));
};

export const formatDayLabel = (day: string, now: Date = new Date()): string => {
  if (day === OLDER_SECTION) return "Older";
  const date = parseDay(day);
  if (!date) return day;
  if (day === toDayKey(now)) return "Today";
  if (day === toDayKey(addDays(now, -1))) return "Yesterday";
  return date.getFullYear() === now.getFullYear() ? format(date, "EEE, MMM d") : format(date, "MMM d, yyyy");
};

/**
 * The URL's `day` for a section: the day's local midnight as a UTC ISO instant (like `startDate`
 * elsewhere), so a shared link covers the sender's day in any time zone; `older` stays as is.
 */
export const toDayParam = (sectionKey: string): string =>
  sectionKey === OLDER_SECTION ? OLDER_SECTION : (parseDay(sectionKey)?.toISOString() ?? sectionKey);

// parseISO reads a bare `YYYY-MM-DD` as local midnight.
const parseDayParam = (day: string): Date | null => {
  const date = parseISO(day);
  return isValid(date) ? date : null;
};

export type DayRange = { startTime?: string; endTime: string };

/**
 * Created-at bounds for a URL `day` as ISO timestamps (end exclusive): a day from its start instant,
 * or everything before the recent days for `older`.
 */
export const dayRange = (day: string | null, now: Date = new Date()): DayRange | null => {
  if (day === OLDER_SECTION) return { endTime: parseDay(olderCutoff(now))!.toISOString() };
  const date = day ? parseDayParam(day) : null;
  if (!date) return null;
  return { startTime: date.toISOString(), endTime: addDays(date, 1).toISOString() };
};

/**
 * The sidebar section showing `groupId` for a URL `day`. A window shared from another time zone overlaps
 * two local days, so it is the one with the group's runs from that window, or the one holding the
 * window's midpoint (the larger overlap) when both or neither have any.
 */
export const selectedSectionKey = (
  sections: DaySection[],
  groupId: string,
  day: string,
  now: Date = new Date()
): string | null => {
  if (day === OLDER_SECTION) return OLDER_SECTION;
  const start = parseDayParam(day);
  if (!start) return null;
  const end = addDays(start, 1);
  const keyAt = (date: Date) => toSectionKey(toDayKey(date), now);
  const midpoint = keyAt(addHours(start, 12));

  // The window covers the end of the earlier day and the start of the later one, so the group's first and
  // last run in a section are enough to tell whether any of them is inside.
  const hasRunsInWindow = (key: string) => {
    const item = sections.find((s) => s.day === key)?.items.find((i) => i.groupId === groupId);
    return !!item && new Date(item.firstEvaluationCreatedAt) < end && new Date(item.lastEvaluationCreatedAt) >= start;
  };
  return [midpoint, keyAt(start), keyAt(subMilliseconds(end, 1))].find(hasRunsInWindow) ?? midpoint;
};

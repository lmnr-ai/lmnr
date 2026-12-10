import { addDays, addHours, format, isValid, parse, parseISO, startOfDay } from "date-fns";

import { compareDaysDesc, OLDER_SECTION } from "@/lib/evaluation/days";

import type { EvaluationGroup, GroupItem, GroupsSortBy } from "./types";

export type GroupTreeNode = {
  /** Path segment shown as the node label. */
  name: string;
  /** Normalized `/`-joined path of this node; unique within one tree. */
  path: string;
  /** Groups whose id resolves to exactly this path (usually 0 or 1). */
  groups: GroupItem[];
  children: GroupTreeNode[];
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

type MutableNode = Omit<GroupTreeNode, "children"> & { children: Map<string, MutableNode> };

const newNode = (name: string, path: string): MutableNode => ({
  name,
  path,
  groups: [],
  children: new Map(),
  lastEvaluationCreatedAt: "",
});

const finalize = (node: MutableNode, sortBy: GroupsSortBy): GroupTreeNode => {
  const children = [...node.children.values()].map((c) => finalize(c, sortBy));
  const groups = [...node.groups];
  if (sortBy === "name") {
    // Folders first, like a file explorer.
    children.sort((a, b) => {
      const aFolder = a.children.length > 0 ? 0 : 1;
      const bFolder = b.children.length > 0 ? 0 : 1;
      return aFolder - bFolder || collator.compare(a.name, b.name);
    });
    groups.sort((a, b) => collator.compare(a.groupId, b.groupId));
  } else {
    children.sort(byActivity);
    groups.sort(byActivity);
  }

  const timestamps = [...groups, ...children].map((x) => x.lastEvaluationCreatedAt).filter(Boolean);
  const lastEvaluationCreatedAt = timestamps.reduce(
    (max, t) => (max === "" || new Date(t).getTime() > new Date(max).getTime() ? t : max),
    ""
  );

  return { ...node, children, groups, lastEvaluationCreatedAt };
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
  return finalize(root, sortBy).children;
};

export const holdsGroup = (node: GroupTreeNode, match: (groupId: string) => boolean): boolean =>
  node.groups.some((g) => match(g.groupId)) || node.children.some((c) => holdsGroup(c, match));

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

/**
 * The sidebar section a URL `day` maps to in this browser's time zone: the local day holding the
 * window's midpoint, i.e. the one it mostly overlaps when the link came from another time zone.
 */
export const dayParamToSectionKey = (day: string, now: Date = new Date()): string | null => {
  if (day === OLDER_SECTION) return OLDER_SECTION;
  const date = parseDayParam(day);
  return date ? toSectionKey(toDayKey(addHours(date, 12)), now) : null;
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

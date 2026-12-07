import { addDays, format, isValid, parse } from "date-fns";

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
  runCount: number;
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
  runCount: 0,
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
  const runCount = [...groups, ...children].reduce((sum, x) => sum + x.runCount, 0);

  return { ...node, children, groups, lastEvaluationCreatedAt, runCount };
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

export const filterGroups = <T extends { groupId: string }>(groups: T[], search: string): T[] => {
  const query = search.trim().toLowerCase();
  if (!query) return groups;
  return groups.filter((g) => g.groupId.toLowerCase().includes(query));
};

/** Regroups per-group day buckets into per-day sections, latest day first. */
export const buildDaySections = (groups: EvaluationGroup[]): DaySection[] => {
  const byDay = new Map<string, GroupItem[]>();
  for (const group of groups) {
    for (const d of group.days) {
      const items = byDay.get(d.day) ?? [];
      items.push({ groupId: group.groupId, lastEvaluationCreatedAt: d.lastEvaluationCreatedAt, runCount: d.runCount });
      byDay.set(d.day, items);
    }
  }
  return [...byDay.entries()].sort(([a], [b]) => (a < b ? 1 : a > b ? -1 : 0)).map(([day, items]) => ({ day, items }));
};

const DAY_FORMAT = "yyyy-MM-dd";

const parseDay = (day: string): Date | null => {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
  const date = parse(day, DAY_FORMAT, new Date());
  return isValid(date) ? date : null;
};

export const toDayKey = (date: Date): string => format(date, DAY_FORMAT);

export const formatDayLabel = (day: string, now: Date = new Date()): string => {
  const date = parseDay(day);
  if (!date) return day;
  if (day === toDayKey(now)) return "Today";
  if (day === toDayKey(addDays(now, -1))) return "Yesterday";
  return date.getFullYear() === now.getFullYear() ? format(date, "EEE, MMM d") : format(date, "MMM d, yyyy");
};

/** Local-midnight bounds of `day` as ISO timestamps; end is exclusive. */
export const dayRange = (day: string | null): { startTime: string; endTime: string } | null => {
  const date = day ? parseDay(day) : null;
  if (!date) return null;
  return { startTime: date.toISOString(), endTime: addDays(date, 1).toISOString() };
};

export const browserTimeZone = (): string => Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";

import type { EvaluationGroup, EvaluationGroupDay } from "@/lib/evaluation/types";

export type { EvaluationGroup, EvaluationGroupDay };

/** One selectable group as shown in the sidebar: the whole group, or its runs on one day. */
export type GroupItem = {
  groupId: string;
  lastEvaluationCreatedAt: string;
  firstEvaluationCreatedAt: string;
  runCount: number;
};

export type GroupsSectionBy = "date" | "none";
export type GroupsSortBy = "activity" | "name";

export type GroupsSidebarSettings = {
  sectionBy: GroupsSectionBy;
  sortBy: GroupsSortBy;
};

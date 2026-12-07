import { parseAsString, useQueryStates } from "nuqs";
import { useCallback, useMemo } from "react";
import useSWR from "swr";

import { useLocalStorage } from "@/hooks/use-local-storage";
import { swrFetcher } from "@/lib/api/fetch-api";

import { browserTimeZone } from "./tree";
import type { EvaluationGroup, GroupsSidebarSettings } from "./types";

export const DEFAULT_GROUPS_SIDEBAR_SETTINGS: GroupsSidebarSettings = { groupBy: "date", sortBy: "activity" };

/** Shared by the sidebar and the page so both hit the same SWR key (the request dedupes). */
export const useEvaluationGroups = (projectId: string | undefined) => {
  const timeZone = useMemo(() => browserTimeZone(), []);
  return useSWR<EvaluationGroup[]>(
    projectId ? `/api/projects/${projectId}/evaluation-groups?tz=${encodeURIComponent(timeZone)}` : null,
    swrFetcher
  );
};

export const useGroupsSidebarSettings = (projectId: string | undefined) => {
  const [stored, setStored] = useLocalStorage<Partial<GroupsSidebarSettings>>(
    `evaluations-groups-sidebar:${projectId}`,
    DEFAULT_GROUPS_SIDEBAR_SETTINGS
  );
  const settings = useMemo<GroupsSidebarSettings>(
    () => ({
      groupBy: stored.groupBy === "none" ? "none" : "date",
      sortBy: stored.sortBy === "name" ? "name" : "activity",
    }),
    [stored.groupBy, stored.sortBy]
  );
  const update = useCallback(
    (patch: Partial<GroupsSidebarSettings>) => setStored((prev) => ({ ...prev, ...patch })),
    [setStored]
  );
  return [settings, update] as const;
};

/** The selected group and, when grouping by date, the selected day (`YYYY-MM-DD`, browser time zone). */
export const useGroupSelection = () =>
  useQueryStates({
    groupId: parseAsString,
    day: parseAsString,
  });

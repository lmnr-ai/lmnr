import { parseAsString, useQueryStates } from "nuqs";
import { useCallback, useMemo, useRef } from "react";
import useSWR from "swr";

import { useProjectContext } from "@/contexts/project-context";
import { useLocalStorage } from "@/hooks/use-local-storage";
import { fetchApi, swrFetcher } from "@/lib/api/fetch-api";
import { useToast } from "@/lib/hooks/use-toast";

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

/** Project-wide `/` folder nesting, stored in `projects.settings.evaluationGroupFolders` (off by default). */
export const useGroupFolders = () => {
  const { toast } = useToast();
  const { project, mutateProject } = useProjectContext();
  const nested = project?.settings.evaluationGroupFolders ?? false;
  // Writes are chained in click order, so a slower older PATCH can't land after a newer one.
  const writeChainRef = useRef<Promise<unknown>>(Promise.resolve());

  const apply = useCallback(
    (value: boolean) =>
      mutateProject((cur) => (cur ? { ...cur, settings: { ...cur.settings, evaluationGroupFolders: value } } : cur), {
        revalidate: false,
      }),
    [mutateProject]
  );

  const setNested = useCallback(
    (value: boolean) => {
      apply(value);
      const write = async () => {
        const { error } = await fetchApi(`/api/projects/${project?.id}/settings`, {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ settings: { evaluationGroupFolders: value } }),
        });
        if (error) {
          apply(!value);
          toast({ variant: "destructive", title: error });
        }
      };
      writeChainRef.current = writeChainRef.current.then(write, write);
    },
    [apply, project?.id, toast]
  );

  return [nested, setNested] as const;
};

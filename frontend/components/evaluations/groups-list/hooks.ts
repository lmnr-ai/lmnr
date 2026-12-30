import { addDays, startOfDay } from "date-fns";
import { parseAsString, useQueryStates } from "nuqs";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import useSWR from "swr";

import { useProjectContext } from "@/contexts/project-context";
import { useLocalStorage } from "@/hooks/use-local-storage";
import { fetchApi, swrFetcher } from "@/lib/api/fetch-api";
import { OLDER_SECTION } from "@/lib/evaluation/days";
import { useToast } from "@/lib/hooks/use-toast";

import { recentDayStarts, toDayKey } from "./tree";
import type { EvaluationGroup, GroupsSidebarSettings } from "./types";

export const DEFAULT_GROUPS_SIDEBAR_SETTINGS: GroupsSidebarSettings = { sectionBy: "date", sortBy: "activity" };

// Buckets come keyed by day start; the sidebar keys days as `YYYY-MM-DD`.
const fetchGroups = async (url: string): Promise<EvaluationGroup[]> => {
  const groups = await swrFetcher<EvaluationGroup[]>(url);
  return groups.map((g) => ({
    ...g,
    days: g.days.map((d) => (d.day === OLDER_SECTION ? d : { ...d, day: toDayKey(new Date(d.day)) })),
  }));
};

/**
 * Shared by the sidebar and the page so both hit the same SWR key (the request dedupes). `today`
 * (from `useToday`) moves the day starts at midnight; the previous data shows while it refetches.
 */
export const useEvaluationGroups = (projectId: string | undefined, today: Date) => {
  const params = new URLSearchParams(recentDayStarts(today).map((start) => ["dayStart", start]));
  return useSWR<EvaluationGroup[]>(
    projectId ? `/api/projects/${projectId}/evaluation-groups?${params}` : null,
    fetchGroups,
    { keepPreviousData: true }
  );
};

export const useGroupsSidebarSettings = (projectId: string | undefined) => {
  const [stored, setStored] = useLocalStorage<Partial<GroupsSidebarSettings>>(
    `evaluations-groups-sidebar:${projectId}`,
    DEFAULT_GROUPS_SIDEBAR_SETTINGS
  );
  const settings = useMemo<GroupsSidebarSettings>(
    () => ({
      sectionBy: stored.sectionBy === "none" ? "none" : "date",
      sortBy: stored.sortBy === "name" ? "name" : "activity",
    }),
    [stored.sectionBy, stored.sortBy]
  );
  const update = useCallback(
    (patch: Partial<GroupsSidebarSettings>) => setStored((prev) => ({ ...prev, ...patch })),
    [setStored]
  );
  return [settings, update] as const;
};

const DAY_CHECK_INTERVAL_MS = 60_000;

/**
 * "Now" for calendar math (section keys, Older's cutoff, Today/Yesterday labels). It changes only when
 * the local calendar day does, so memos keyed on it recompute when the day rolls over with the page open.
 */
export const useToday = (): Date => {
  const [today, setToday] = useState(() => new Date());
  useEffect(() => {
    const check = () => {
      const now = new Date();
      if (toDayKey(now) !== toDayKey(today)) setToday(now);
    };
    // Timers count elapsed run time, which can pause while the machine sleeps, so the midnight timeout
    // alone can fire hours late; re-check against the wall clock on wake/focus and once a minute.
    const msToMidnight = startOfDay(addDays(today, 1)).getTime() - Date.now();
    const timeout = setTimeout(check, Math.max(msToMidnight, 0) + 1000);
    const interval = setInterval(check, DAY_CHECK_INTERVAL_MS);
    document.addEventListener("visibilitychange", check);
    window.addEventListener("focus", check);
    return () => {
      clearTimeout(timeout);
      clearInterval(interval);
      document.removeEventListener("visibilitychange", check);
      window.removeEventListener("focus", check);
    };
  }, [today]);
  return today;
};

/**
 * The selected group and, when sectioned by date, the selected day: its start as a UTC ISO instant
 * (`toDayParam`), or `older`.
 */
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
  // Last value the server accepted, and sequence numbers of the latest requested / settled write.
  const confirmedRef = useRef(nested);
  const latestRef = useRef(0);
  const settledRef = useRef(0);

  const apply = useCallback(
    (value: boolean) =>
      mutateProject((cur) => (cur ? { ...cur, settings: { ...cur.settings, evaluationGroupFolders: value } } : cur), {
        revalidate: false,
      }),
    [mutateProject]
  );

  const setNested = useCallback(
    (value: boolean) => {
      // With nothing in flight, what's shown is what the server has.
      if (settledRef.current === latestRef.current) confirmedRef.current = nested;
      const seq = ++latestRef.current;
      apply(value);
      const write = async () => {
        const { error } = await fetchApi(`/api/projects/${project?.id}/settings`, {
          method: "PATCH",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ settings: { evaluationGroupFolders: value } }),
        });
        settledRef.current = seq;
        if (!error) {
          confirmedRef.current = value;
          return;
        }
        toast({ variant: "destructive", title: error });
        // Only the latest toggle decides what's shown; a newer write still in flight settles it.
        if (seq === latestRef.current) apply(confirmedRef.current);
      };
      writeChainRef.current = writeChainRef.current.then(write, write);
    },
    [apply, nested, project?.id, toast]
  );

  return [nested, setNested] as const;
};

"use client";

import { type Row } from "@tanstack/react-table";
import { isEmpty, map } from "lodash";
import { useParams, usePathname, useSearchParams } from "next/navigation";
import { memo, type PropsWithChildren, type RefObject, useCallback, useEffect, useMemo, useRef } from "react";
import { useSWRConfig } from "swr";

import { useTraceViewNavigation } from "@/components/traces/trace-view/navigation-context";
import { useTracesStoreContext } from "@/components/traces/traces-store";
import {
  prefetchTraceClusters,
  traceClustersKey,
} from "@/components/traces/traces-table/clusters-cell/use-trace-clusters";
import { FETCH_SIZE, ROW_HEIGHT } from "@/components/traces/traces-table/constants";
import { TracesEmptyRow } from "@/components/traces/traces-table/empty-row";
import { type buildColumnDefs, buildFetchParams } from "@/components/traces/traces-table/traces-table-store";
import { InfiniteDataTable } from "@/components/ui/infinite-datatable";
import { useInfiniteScroll } from "@/components/ui/infinite-datatable/hooks";
import { useLocalStorage } from "@/hooks/use-local-storage.tsx";
import { type TraceCluster } from "@/lib/actions/traces/clusters";
import { useRealtime } from "@/lib/hooks/use-realtime";
import { useToast } from "@/lib/hooks/use-toast";
import { applyTracePartial, mergeTraceDelta, realtimeTraceToRow, type TracePartial } from "@/lib/traces/realtime";
import { type RealtimeAgentInputPayload, type RealtimeTracePayload, type TraceRow } from "@/lib/traces/types";

// Fixed height so the input and clusters cells get two lines; cells center within it.
const getRowClassName = () => "h-[52px] [&>td]:items-center";

export interface TracesTableContentsProps {
  refetchRef: RefObject<() => void>;
  columnDefs: ReturnType<typeof buildColumnDefs>;
  effectiveColumns: ReturnType<typeof buildColumnDefs>;
  pinnedColumns: string[];
  columnSqls: (string | undefined)[];
  filter: string[];
  textSearchFilter: string | null;
  searchMode: "text" | "ai";
  sortBy?: string;
  sortDirection?: "asc" | "desc";
  onSort: (columnId: string, direction: "asc" | "desc") => void;
  onClearFilters: () => void;
  pastHours: string | null;
  startDate: string | null;
  endDate: string | null;
  searchIn: string[];
  isViewLoading: boolean;
}

export const TracesTableContents = memo(function TracesTableContents({
  children,
  refetchRef,
  columnDefs,
  effectiveColumns,
  pinnedColumns,
  columnSqls,
  filter,
  textSearchFilter,
  searchMode,
  sortBy,
  sortDirection,
  onSort,
  onClearFilters,
  pastHours,
  startDate,
  endDate,
  searchIn,
  isViewLoading,
}: PropsWithChildren<TracesTableContentsProps>) {
  const searchParams = useSearchParams();
  const pathName = usePathname();
  const { projectId } = useParams();
  const { toast } = useToast();
  const { mutate: globalMutate } = useSWRConfig();

  const [realtimeEnabled] = useLocalStorage("traces-table:realtime", false);

  const traceId = useTracesStoreContext((s) => s.traceId);
  const onRowClick = useTracesStoreContext((s) => s.setTraceId);
  const incrementStat = useTracesStoreContext((s) => s.incrementStat);
  const isTraceInTimeRange = useTracesStoreContext((s) => s.isTraceInTimeRange);

  const { setNavigationRefList } = useTraceViewNavigation();
  const isCurrentTimestampIncluded = !!pastHours || (!!endDate && new Date(endDate) >= new Date());

  const fetchTraces = useCallback(
    async (pageNumber: number) => {
      try {
        const urlParams = buildFetchParams(
          {
            pageNumber,
            pageSize: FETCH_SIZE,
            filter,
            sortBy: sortBy ?? null,
            sortDirection: sortDirection?.toUpperCase() as string | null,
          },
          columnDefs
        );

        if (pastHours != null) urlParams.set("pastHours", pastHours);
        if (startDate != null) urlParams.set("startDate", startDate);
        if (endDate != null) urlParams.set("endDate", endDate);

        if (typeof textSearchFilter === "string" && textSearchFilter.length > 0) {
          urlParams.set("search", textSearchFilter);
          if (searchMode === "ai") urlParams.set("searchMode", "ai");
        }

        if (isEmpty(searchIn) || searchIn?.length === 2) {
          urlParams.append("searchIn", "input");
          urlParams.append("searchIn", "output");
        } else if (searchIn?.length > 0) {
          urlParams.set("searchIn", searchIn[0]);
        }

        const url = `/api/projects/${projectId}/traces?${urlParams.toString()}`;

        const res = await fetch(url, {
          method: "GET",
          headers: {
            "Content-Type": "application/json",
          },
        });

        if (!res.ok) {
          const text = (await res.json()) as { error: string };
          throw new Error(text.error);
        }

        const data = (await res.json()) as { items: TraceRow[] };

        data.items.map((trace) =>
          globalMutate(`/api/projects/${projectId}/traces/${trace.id}/tags`, trace.traceTags ?? [], {
            revalidate: false,
          })
        );

        // Off the critical path: rows render while their clusters load.
        void prefetchTraceClusters(String(projectId), data.items, globalMutate).then((clustersError) => {
          if (clustersError) {
            toast({ title: "Failed to load clusters", description: clustersError, variant: "destructive" });
          }
        });

        return { items: data.items, count: 0 };
      } catch (error) {
        toast({
          title: "Error",
          description: error instanceof Error ? error.message : "Failed to load traces. Please try again.",
          variant: "destructive",
        });
        throw error;
      }
    },
    [
      columnDefs,
      endDate,
      filter,
      pastHours,
      projectId,
      searchIn,
      sortBy,
      sortDirection,
      startDate,
      textSearchFilter,
      searchMode,
      toast,
      globalMutate,
    ]
  );

  const {
    data: traces,
    hasMore,
    isFetching,
    isLoading,
    fetchNextPage,
    refetch,
    updateData,
  } = useInfiniteScroll<TraceRow>({
    fetchFn: fetchTraces,
    enabled: !!(pastHours || (startDate && endDate)),
    deps: [
      endDate,
      filter,
      pastHours,
      projectId,
      searchIn,
      sortBy,
      sortDirection,
      startDate,
      textSearchFilter,
      searchMode,
      columnSqls,
    ],
  });

  useEffect(() => {
    refetchRef.current = refetch;
  }, [refetch, refetchRef]);

  useEffect(() => {
    setNavigationRefList(map(traces, "id"));
  }, [setNavigationRefList, traces]);

  // Realtime for a trace arrives as separate fragments (stats delta,
  // agent_input) that can land out of order — the agent_input event is often
  // published before the trace_update that seeds the row. Buffer fragments for
  // not-yet-loaded rows by traceId (latest wins) and merge them in when the
  // row appears. Held in a ref: survives renders, must not trigger one.
  const pendingFragmentsRef = useRef<Map<string, TracePartial>>(new Map());

  // Accumulate the delta onto the row; seed a new one. Any buffered fragment
  // for the trace is merged in as the row lands.
  const updateRealtimeTrace = useCallback(
    (payload: RealtimeTracePayload) => {
      const drainFragments = (row: TraceRow): TraceRow => {
        const pending = pendingFragmentsRef.current.get(payload.id);
        if (!pending) return row;
        pendingFragmentsRef.current.delete(payload.id);
        return applyTracePartial(row, pending);
      };

      // Clusters normally arrive with the page's batch fetch; a realtime row has none yet (clustering runs
      // later), so seed an empty list unless the trace already has one.
      void globalMutate<TraceCluster[]>(traceClustersKey(String(projectId), payload.id), (current) => current ?? [], {
        revalidate: false,
      });

      updateData((currentTraces) => {
        if (!currentTraces) return currentTraces;

        const existingTraceIndex = currentTraces.findIndex((trace) => trace.id === payload.id);

        // Always accumulate onto a loaded row — `startTime` is this batch's min
        // span start, not the trace start, so the range gate would wrongly drop it.
        if (existingTraceIndex !== -1) {
          const newTraces = [...currentTraces];
          newTraces[existingTraceIndex] = drainFragments(mergeTraceDelta(newTraces[existingTraceIndex], payload));
          return newTraces;
        }

        // Range gate only decides whether to admit a NEW row.
        if (!payload.startTime || !isTraceInTimeRange(payload.startTime)) {
          return currentTraces;
        }

        const newTraces = [drainFragments(realtimeTraceToRow(payload)), ...currentTraces];

        if (newTraces.length > FETCH_SIZE) {
          newTraces.splice(FETCH_SIZE);
        }

        incrementStat(payload.startTime, payload.status === "error");

        return newTraces;
      });
    },
    [updateData, isTraceInTimeRange, incrementStat, globalMutate, projectId]
  );

  // Merge a trace fragment onto its row, or buffer it if the row isn't loaded
  // yet (the fragment's event beat the trace_update). setData runs its updater
  // synchronously (Zustand), so `applied` is reliable right after.
  const mergeFragmentOrBuffer = useCallback(
    (traceId: string, fragment: TracePartial) => {
      let applied = false;
      updateData((currentTraces) => {
        if (!currentTraces) return currentTraces;
        const idx = currentTraces.findIndex((trace) => trace.id === traceId);
        if (idx === -1) return currentTraces;
        const newTraces = [...currentTraces];
        newTraces[idx] = applyTracePartial(newTraces[idx], fragment);
        applied = true;
        return newTraces;
      });
      if (!applied) {
        const prev = pendingFragmentsRef.current.get(traceId);
        pendingFragmentsRef.current.set(traceId, { ...prev, ...fragment });
      }
    },
    [updateData]
  );

  const eventHandlers = useMemo(
    () => ({
      trace_update: (event: MessageEvent) => {
        try {
          const payload = JSON.parse(event.data) as { traces?: RealtimeTracePayload[] };
          if (payload.traces && Array.isArray(payload.traces)) {
            for (const trace of payload.traces) {
              updateRealtimeTrace(trace);
            }
          }
        } catch (e) {
          console.warn("Failed to parse realtime trace: ", e);
        }
      },
      trace_agent_input_update: (event: MessageEvent) => {
        try {
          const payload = JSON.parse(event.data) as RealtimeAgentInputPayload;
          if (payload?.traceId) {
            mergeFragmentOrBuffer(payload.traceId, { agentInput: payload.agentInput });
          }
        } catch (e) {
          console.warn("Failed to parse realtime agent input: ", e);
        }
      },
    }),
    [updateRealtimeTrace, mergeFragmentOrBuffer]
  );

  useRealtime({
    key: "traces",
    projectId: projectId as string,
    enabled: realtimeEnabled && filter.length === 0 && !textSearchFilter && isCurrentTimestampIncluded,
    eventHandlers,
  });

  const handleRowClick = useCallback(
    (row: Row<TraceRow>) => {
      onRowClick?.(row.id);
    },
    [onRowClick]
  );

  const getRowHref = useCallback(
    (row: Row<TraceRow>) => {
      const params = new URLSearchParams(searchParams.toString());
      params.set("traceId", row.id);
      params.delete("spanId");
      return `${pathName}?${params.toString()}`;
    },
    [pathName, searchParams]
  );

  return (
    <InfiniteDataTable<TraceRow>
      className="w-full"
      columns={effectiveColumns}
      data={traces}
      getRowId={(trace) => trace.id}
      onRowClick={handleRowClick}
      focusedRowId={traceId || searchParams.get("traceId")}
      hasMore={!textSearchFilter && hasMore}
      isFetching={isFetching}
      isLoading={isLoading || isViewLoading}
      fetchNextPage={fetchNextPage}
      getRowHref={getRowHref}
      emptyRow={<TracesEmptyRow hasFilters={filter.length > 0 || !!textSearchFilter} onClearFilters={onClearFilters} />}
      pinnedColumns={pinnedColumns}
      estimatedRowHeight={ROW_HEIGHT}
      getRowClassName={getRowClassName}
      sortBy={sortBy}
      sortDirection={sortDirection}
      onSort={onSort}
    >
      {children}
    </InfiniteDataTable>
  );
});

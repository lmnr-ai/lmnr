"use client";

import { type RefObject } from "react";

import AdvancedSearch, { type AdvancedSearchValue } from "@/components/common/advanced-search";
import { RealtimeToggle } from "@/components/traces/realtime-toggle";
import TracesChart from "@/components/traces/traces-chart";
import { RESOURCE } from "@/components/traces/traces-table/constants";
import TracesColumnsMenu from "@/components/traces/traces-table/traces-columns-menu";
import { type buildColumnDefs } from "@/components/traces/traces-table/traces-table-store";
import DateRangeFilter from "@/components/ui/date-range-filter";
import DataTableFilter from "@/components/ui/infinite-datatable/ui/datatable-filter";
import { type ColumnFilter } from "@/components/ui/infinite-datatable/ui/datatable-filter/utils";
import RefreshButton from "@/components/ui/infinite-datatable/ui/refresh-button.tsx";
import ViewsToolbar from "@/components/ui/infinite-datatable/views/views-toolbar";
import { type Filter } from "@/lib/actions/common/filters";

interface TracesTableControlsProps {
  projectId: string;
  allFilters: ColumnFilter[];
  filters: Filter[];
  onFiltersChange: (filters: Filter[]) => void;
  columnLabels: {
    id: string;
    label: string;
    onDelete?: () => void;
  }[];
  columnDefs: ReturnType<typeof buildColumnDefs>;
  onRefresh: () => void;
  searchValue: AdvancedSearchValue;
  onSearchChange: (value: AdvancedSearchValue) => void;
  chartContainerRef: RefObject<HTMLDivElement | null>;
}

export function TracesTableControls({
  projectId,
  allFilters,
  filters,
  onFiltersChange,
  columnLabels,
  columnDefs,
  onRefresh,
  searchValue,
  onSearchChange,
  chartContainerRef,
}: TracesTableControlsProps) {
  return (
    <>
      <div className="flex w-full flex-wrap gap-2">
        <DataTableFilter columns={allFilters} filters={filters} onFiltersChange={onFiltersChange} />
        <TracesColumnsMenu columnLabels={columnLabels} columnDefs={columnDefs} />
        <ViewsToolbar projectId={projectId} resource={RESOURCE} />
        <DateRangeFilter />
        <RefreshButton onClick={onRefresh} variant="outline" />
        <RealtimeToggle storageKey="traces-table:realtime" />
      </div>
      <div className="w-full px-px">
        <AdvancedSearch
          value={searchValue}
          onChange={onSearchChange}
          filters={allFilters}
          storageKey={`traces-${projectId}`}
          resource="traces"
          uuidFilterColumn="id"
          allowAiSearch
          placeholder="Search by root span name, tokens, tags, full text and more..."
          className="w-full flex-1"
        />
      </div>
      <TracesChart className="w-full bg-secondary rounded border p-2" containerRef={chartContainerRef} />
    </>
  );
}

import { type ColumnDef } from "@tanstack/react-table";
import { capitalize } from "lodash";

import ClientTimestampFormatter from "@/components/client-timestamp-formatter";
import ClusterIcon from "@/components/signal/clusters-section/cluster-icon";
import TagsCell from "@/components/tags/tags-cell";
import TraceTagsCell from "@/components/tags/trace-tags-cell";
import { CostCell, DurationCell, TokensCell } from "@/components/traces/cells";
import { SnippetPreview } from "@/components/traces/snippet-preview";
import { createSpanTypeIcon } from "@/components/traces/span-type-icon";
import TraceClustersCell from "@/components/traces/traces-table/clusters-cell/trace-clusters-cell";
import InputCell from "@/components/traces/traces-table/input-cell";
import RootSpanCell from "@/components/traces/traces-table/root-span-cell";
import SessionIdCell from "@/components/traces/traces-table/session-id-cell";
import UserIdCell from "@/components/traces/user-preview/user-id-cell";
import CopyTooltip from "@/components/ui/copy-tooltip.tsx";
import { type ColumnFilter } from "@/components/ui/infinite-datatable/ui/datatable-filter/utils";
import JsonTooltip from "@/components/ui/json-tooltip";
import Mono from "@/components/ui/mono";
import { getClusterColorById } from "@/lib/clusters/colors";
import { SpanType, type TraceRow } from "@/lib/traces/types";
import { cn } from "@/lib/utils";

export const PREVIEW_COLUMN: ColumnDef<TraceRow, any> = {
  id: "preview",
  header: "Preview",
  enableResizing: true,
  size: 420,
  cell: (row) => (
    <SnippetPreview
      inputSnippet={row.row.original.inputSnippet}
      outputSnippet={row.row.original.outputSnippet}
      attributesSnippet={row.row.original.attributesSnippet}
      snippetsCount={row.row.original.snippetsCount}
      variant="table"
    />
  ),
};

export const columns: ColumnDef<TraceRow, any>[] = [
  {
    cell: (row) => (
      <div
        className={cn("mx-auto h-8 w-1 rounded-full bg-success", {
          "bg-destructive": row.getValue() === "error",
        })}
      />
    ),
    accessorKey: "status",
    header: () => <div />,
    id: "status",
    enableSorting: true,
    meta: { sql: "status", cellClassName: "px-0" },
    size: 32,
  },
  {
    cell: (row) => (
      <CopyTooltip value={row.getValue()} className="block truncate">
        <Mono className="text-xs">{row.getValue()}</Mono>
      </CopyTooltip>
    ),
    header: "ID",
    accessorKey: "id",
    id: "id",
    size: 150,
    meta: { sql: "id" },
  },
  {
    accessorKey: "topSpanType",
    header: "Root span",
    id: "top_span_type",
    enableSorting: true,
    meta: { sql: "top_span_type" },
    cell: (row) => <RootSpanCell trace={row.row.original} />,
    size: 160,
  },
  {
    cell: (row) => <InputCell agentInput={row.getValue()} spanType={row.row.original.topSpanType} />,
    accessorKey: "agentInput",
    header: "Input",
    id: "agent_input",
    enableSorting: true,
    meta: { sql: "agent_input" },
    size: 335,
  },
  {
    cell: (row) => <TraceClustersCell traceId={row.row.original.id} />,
    header: "Clusters",
    id: "clusters",
    size: 320,
  },
  {
    accessorFn: (row) => row.startTime,
    header: "Start time",
    cell: (row) => <ClientTimestampFormatter className="text-foreground-100" timestamp={String(row.getValue())} />,
    id: "start_time",
    enableSorting: true,
    meta: { sql: "start_time" },
    size: 80,
  },
  {
    accessorFn: (row) => new Date(row.endTime).getTime() - new Date(row.startTime).getTime(),
    header: "Duration",
    id: "duration",
    enableSorting: true,
    meta: { sql: "duration" },
    cell: (row) => (
      <DurationCell
        className="text-foreground-100"
        startTime={row.row.original.startTime}
        endTime={row.row.original.endTime}
      />
    ),
    size: 80,
  },
  {
    accessorFn: (row) => row.totalCost,
    header: "Cost",
    id: "cost",
    enableSorting: true,
    meta: { sql: "total_cost" },
    cell: (row) => <CostCell stats={row.row.original} />,
    size: 100,
  },
  {
    accessorFn: (row) => row.totalTokens ?? 0,
    header: "Tokens",
    id: "total_tokens",
    enableSorting: true,
    meta: { sql: "total_tokens" },
    cell: (row) => (
      <TokensCell
        className="text-foreground-100"
        totalClassName="text-foreground-300"
        stats={row.row.original}
        showCacheInline
      />
    ),
    size: 220,
  },
  {
    accessorFn: (row) => row.spanTags,
    cell: (row) => {
      const tags = row.getValue() as string[];
      if (tags?.length > 0) return <TagsCell tags={tags} />;
      return "-";
    },
    header: "Span tags",
    accessorKey: "spanTags",
    id: "span_tags",
    enableSorting: true,
    meta: { sql: "tags" },
  },
  {
    cell: (row) => <TraceTagsCell traceId={row.row.original.id} />,
    header: "Tags",
    id: "trace_tags",
    enableSorting: true,
    meta: { sql: "trace_tags" },
  },
  {
    accessorFn: (row) => row.metadata,
    header: "Metadata",
    id: "metadata",
    enableSorting: true,
    meta: { sql: "metadata" },
    cell: (row) => <JsonTooltip data={row.getValue()} columnSize={row.column.getSize()} />,
    size: 100,
  },
  {
    cell: (row) => <SessionIdCell sessionId={row.getValue()} traceId={row.row.original.id} />,
    header: "Session ID",
    accessorKey: "sessionId",
    id: "session_id",
    enableSorting: true,
    meta: { sql: "session_id" },
    size: 160,
  },
  {
    cell: (row) => <UserIdCell userId={row.getValue()} />,
    header: "User ID",
    accessorKey: "userId",
    id: "user_id",
    enableSorting: true,
    meta: { sql: "user_id" },
    size: 160,
  },
];

export const filters: ColumnFilter[] = [
  {
    name: "ID",
    key: "id",
    dataType: "string",
  },
  {
    name: "Session ID",
    key: "session_id",
    dataType: "string",
    emptiable: true,
  },
  {
    name: "Duration",
    key: "duration",
    dataType: "number",
  },
  {
    name: "Root span",
    key: "top_span_type",
    dataType: "enum",
    options: Object.values(SpanType).map((v) => ({
      label: v,
      value: v,
      icon: createSpanTypeIcon(v, "w-4 h-4", 14),
    })),
  },
  {
    name: "Root span name",
    key: "top_span_name",
    dataType: "string",
  },
  {
    name: "Span names",
    key: "span_names",
    dataType: "array",
  },
  {
    name: "Clusters",
    key: "clusters",
    dataType: "array",
    valueIcon: (_value, id) => <ClusterIcon iconVariant="box" color={getClusterColorById(id)} size={12} />,
  },
  {
    name: "Input",
    key: "agent_input",
    dataType: "string",
  },
  {
    name: "Input cost",
    key: "input_cost",
    dataType: "number",
  },
  {
    name: "Output cost",
    key: "output_cost",
    dataType: "number",
  },
  {
    name: "Total cost",
    key: "total_cost",
    dataType: "number",
  },
  {
    name: "Input tokens",
    key: "input_tokens",
    dataType: "number",
  },
  {
    name: "Output tokens",
    key: "output_tokens",
    dataType: "number",
  },
  {
    name: "Total tokens",
    key: "total_tokens",
    dataType: "number",
  },
  {
    name: "Status",
    dataType: "enum",
    key: "status",
    options: ["success", "error"].map((v) => ({
      label: capitalize(v),
      value: v,
    })),
  },
  {
    name: "Span tags",
    dataType: "array",
    key: "tags",
  },
  {
    name: "Tags",
    dataType: "array",
    key: "trace_tags",
  },
  {
    name: "Metadata",
    key: "metadata",
    dataType: "json",
  },
  {
    name: "User ID",
    key: "user_id",
    dataType: "string",
    emptiable: true,
  },
];

export const defaultTracesColumnOrder = [
  "status",
  "top_span_type",
  "agent_input",
  "clusters",
  "start_time",
  "duration",
  "total_tokens",
  "session_id",
  "user_id",
  "id",
  "cost",
  "trace_tags",
  "span_tags",
  "metadata",
];

// Still in the columns menu; off by default to match the design's row.
export const defaultTracesColumnVisibility: Record<string, boolean> = {
  id: false,
  cost: false,
  trace_tags: false,
  span_tags: false,
  metadata: false,
};

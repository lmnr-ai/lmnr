import { useMemo } from "react";

import { type ChartConfig, ChartType } from "@/components/chart-builder/types";
import { type ColumnInfo, transformDataToColumns } from "@/components/chart-builder/utils";
import { useDashboardEditorStoreContext } from "@/components/dashboards/editor/dashboard-editor-store";
import { Label } from "@/components/ui/label";

import ValueFormatPicker from "./value-format-picker";

/** The columns whose values the chart shows as numbers, so each can take a format. */
const valueColumns = (config: ChartConfig, columns: ColumnInfo[]): string[] => {
  switch (config.type) {
    case ChartType.Table: {
      const formatted = Object.keys(config.columnFormats ?? {});
      const numeric = columns.filter((column) => column.type === "number").map((column) => column.name);
      return [...numeric, ...formatted.filter((name) => !numeric.includes(name))];
    }
    case ChartType.Value: {
      const column = columns.find((c) => c.name === config.y) ?? columns[0];
      if (column) return column.type === "string" ? [] : [column.name];
      return config.y ? [config.y] : [];
    }
    case ChartType.HorizontalBarChart:
      return config.x ? [config.x] : [];
    default:
      return config.y ? [config.y] : [];
  }
};

/** Value formats for the chart's value columns: one for a chart, one per numeric column for a table. */
const ValueFormatField = () => {
  const { config, data, setColumnFormat } = useDashboardEditorStoreContext((state) => ({
    config: state.chart.settings.config,
    data: state.data,
    setColumnFormat: state.setColumnFormat,
  }));
  const columns = useMemo(() => valueColumns(config, transformDataToColumns(data)), [config, data]);

  if (columns.length === 0) return null;

  if (config.type !== ChartType.Table) {
    return (
      <div className="grid gap-1">
        <Label className="font-semibold text-xs">Value format</Label>
        <ValueFormatPicker
          format={config.columnFormats?.[columns[0]]}
          onChange={(format) => setColumnFormat(columns[0], format)}
        />
      </div>
    );
  }

  return (
    <div className="grid gap-3">
      <Label className="font-semibold text-xs">Column formats</Label>
      {columns.map((column) => (
        <div key={column} className="grid gap-1">
          <span className="truncate font-mono text-xs">{column}</span>
          <ValueFormatPicker
            format={config.columnFormats?.[column]}
            onChange={(format) => setColumnFormat(column, format)}
          />
        </div>
      ))}
    </div>
  );
};

export default ValueFormatField;

import { useMemo } from "react";

import { type ChartConfig, ChartType } from "@/components/chart-builder/types";
import { type ColumnInfo, transformDataToColumns } from "@/components/chart-builder/utils";
import { useDashboardEditorStoreContext } from "@/components/dashboards/editor/dashboard-editor-store";
import { Label } from "@/components/ui/label";

import ValueFormatButtons from "./value-format-buttons";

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

interface ValueFormatFieldProps {
  /**
   * The config the preview renders. Standard mode derives its axes from the form and stores them
   * only after the query regenerates, so the stored x/y can still name the previous column.
   * Null means the preview has nothing to plot yet; undefined falls back to the stored config.
   */
  previewConfig?: ChartConfig | null;
}

/** Value formats for the chart's value columns: one for a chart, one per numeric column for a table. */
const ValueFormatField = ({ previewConfig }: ValueFormatFieldProps) => {
  const { storedConfig, data, setColumnFormat } = useDashboardEditorStoreContext((state) => ({
    storedConfig: state.chart.settings.config,
    data: state.data,
    setColumnFormat: state.setColumnFormat,
  }));
  const config = previewConfig === undefined ? storedConfig : previewConfig;
  const columns = useMemo(() => (config ? valueColumns(config, transformDataToColumns(data)) : []), [config, data]);

  if (!config || columns.length === 0) return null;

  if (config.type !== ChartType.Table) {
    return (
      <div className="grid gap-1">
        <Label className="font-semibold text-xs">
          Value format <span className="font-normal text-muted-foreground">(optional)</span>
        </Label>
        <ValueFormatButtons
          label="Value format"
          format={storedConfig.columnFormats?.[columns[0]]}
          onChange={(format) => setColumnFormat(columns[0], format)}
        />
      </div>
    );
  }

  return (
    <div className="grid gap-3">
      <Label className="font-semibold text-xs">
        Column formats <span className="font-normal text-muted-foreground">(optional)</span>
      </Label>
      {columns.map((column) => (
        <div key={column} className="grid gap-1">
          <span className="truncate font-mono text-xs">{column}</span>
          <ValueFormatButtons
            label={`${column} format`}
            format={storedConfig.columnFormats?.[column]}
            onChange={(format) => setColumnFormat(column, format)}
          />
        </div>
      ))}
    </div>
  );
};

export default ValueFormatField;

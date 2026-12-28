import { useMemo } from "react";

import { type ChartConfig, ChartType } from "@/components/chart-builder/types";
import { type ColumnInfo, transformDataToColumns } from "@/components/chart-builder/utils";
import { useDashboardEditorStoreContext } from "@/components/dashboards/editor/dashboard-editor-store";
import { Label } from "@/components/ui/label";

import ValueFormatButtons from "./value-format-buttons";

/** The columns whose values the chart shows as numbers, so each can take a format. */
const valueColumns = (config: ChartConfig, columns: ColumnInfo[]): string[] => {
  switch (config.type) {
    case ChartType.Table:
      // A formatted column stays listed even when typed as text (quoted Int128/Decimal), so it can be cleared.
      return columns
        .filter((column) => column.type === "number" || config.columnFormats?.[column.name])
        .map((column) => column.name);
    case ChartType.HorizontalBarChart:
      return config.x ? [config.x] : [];
    case ChartType.Value: {
      // Like the renderer: a `y` missing from the result falls back to the first column.
      const name = columns.some((column) => column.name === config.y) ? config.y : (columns[0]?.name ?? config.y);
      return name ? [name] : [];
    }
    default:
      return config.y ? [config.y] : [];
  }
};

/**
 * Value formats for the chart's value columns: one for a chart, one per numeric column for a table.
 * `config` is what the preview renders (null: nothing to plot yet); in Standard mode its axes run
 * ahead of the stored config's, which update only when the query regenerates.
 */
const ValueFormatField = ({ config }: { config: ChartConfig | null }) => {
  const { storedConfig, data, setColumnFormat } = useDashboardEditorStoreContext((state) => ({
    storedConfig: state.chart.settings.config,
    data: state.data,
    setColumnFormat: state.setColumnFormat,
  }));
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

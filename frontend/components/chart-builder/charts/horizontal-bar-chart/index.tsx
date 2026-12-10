import { useMemo } from "react";

import { createAxisFormatter } from "@/lib/charts/time";
import { formatValue, toFormattableNumber, type ValueFormat } from "@/lib/charts/value-format";

import { calculateDataMax, isErrorSeries } from "../utils";
import BarRow from "./bar-row";

interface HorizontalBarChartProps {
  data: Record<string, any>[];
  x: string;
  y: string;
  /** The value column's (`x`) format; unset keeps compact labels and full tooltip numbers. */
  format?: ValueFormat;
  onBarClick?: (rowData: Record<string, any>) => void;
}

/** One bar per row, scaled to the largest value; plain HTML so long lists scroll inside the card. */
const HorizontalBarChart = ({ data, x, y, format, onBarClick }: HorizontalBarChartProps) => {
  const formatters = useMemo(() => {
    if (format) {
      const formatted = (value: unknown) => {
        const number = toFormattableNumber(value);
        return number === null ? String(value) : formatValue(number, format);
      };
      return { label: formatted, tooltip: formatted };
    }
    return { label: createAxisFormatter(data, x), tooltip: (value: unknown) => (Number(value) || 0).toLocaleString() };
  }, [data, x, format]);
  const max = useMemo(() => calculateDataMax(data, [x]), [data, x]);

  return (
    <div className="no-scrollbar scroll-fade-y mt-1 grid min-h-0 flex-1 auto-rows-min grid-cols-[minmax(0,1fr)_auto] gap-x-3 gap-y-1 overflow-y-auto">
      {data.map((row, i) => {
        const category = y !== x ? String(row[y]) : "";
        return (
          <BarRow
            key={i}
            category={category}
            value={Number(row[x]) || 0}
            formattedValue={formatters.label(row[x])}
            tooltipValue={formatters.tooltip(row[x])}
            isError={isErrorSeries(category)}
            max={max}
            valueLabel={x}
            onClick={onBarClick && (row.trace_id || row.id) ? () => onBarClick(row) : undefined}
          />
        );
      })}
    </div>
  );
};

export default HorizontalBarChart;

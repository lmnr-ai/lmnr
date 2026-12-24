import { type ValueFormat } from "@/lib/charts/value-format";

import { formatMetricValue } from "./format-value";

interface ChartTotalProps {
  value: number;
  metricColumn?: string;
  format?: ValueFormat;
}

const ChartTotal = ({ value, metricColumn, format }: ChartTotalProps) => (
  <span className="mb-2 min-h-fit shrink-0 truncate pl-1 text-2xl font-medium">
    {formatMetricValue(value, metricColumn, format)}
  </span>
);

export default ChartTotal;

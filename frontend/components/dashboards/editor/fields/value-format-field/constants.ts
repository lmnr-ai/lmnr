import { type ValueFormat, type ValueFormatType } from "@/lib/charts/value-format";

export interface Option<T extends string> {
  value: T;
  label: string;
}

/** "default" is no format: the chart keeps its built-in formatting. */
export const FORMAT_TYPES: Option<ValueFormatType | "default">[] = [
  { value: "default", label: "Default" },
  { value: "number", label: "Number" },
  { value: "duration", label: "Duration" },
  { value: "percent", label: "Percent" },
  { value: "currency", label: "Currency (USD)" },
  { value: "bytes", label: "Bytes" },
];

export const INITIAL_FORMATS: Record<ValueFormatType, ValueFormat> = {
  number: { type: "number", compact: false },
  duration: { type: "duration", input: "ms", output: "auto" },
  percent: { type: "percent", input: "percent" },
  currency: { type: "currency" },
  bytes: { type: "bytes" },
};

export const DURATION_INPUTS: Option<"ms" | "s">[] = [
  { value: "ms", label: "Milliseconds" },
  { value: "s", label: "Seconds" },
];

export const DURATION_OUTPUTS: Option<"auto" | "s" | "m" | "h">[] = [
  { value: "auto", label: "Auto (850ms, 4m 12s)" },
  { value: "s", label: "Seconds" },
  { value: "m", label: "Minutes" },
  { value: "h", label: "Hours" },
];

export const NUMBER_STYLES: Option<"plain" | "compact">[] = [
  { value: "plain", label: "Plain (1,234)" },
  { value: "compact", label: "Compact (1.2K)" },
];

export const PERCENT_INPUTS: Option<"percent" | "ratio">[] = [
  { value: "percent", label: "0 to 100" },
  { value: "ratio", label: "0 to 1 ratio" },
];

export const DECIMALS: Option<string>[] = [
  { value: "auto", label: "Auto" },
  ...[0, 1, 2, 3, 4].map((n) => ({ value: String(n), label: String(n) })),
];

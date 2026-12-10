import { z } from "zod/v4";

/**
 * A chart value's format, chosen per result column in the chart editor (or set by the CLI and the
 * Laminar agent). Only the type is chosen; units and precision follow the value. Unset keeps each
 * surface's default (compact axis ticks, column-name guesses on value cards and totals).
 */
export const VALUE_FORMAT_TYPES = ["number", "duration", "percent", "currency", "bytes"] as const;

export const ValueFormatSchema = z.object({ type: z.enum(VALUE_FORMAT_TYPES) });

export type ValueFormat = z.infer<typeof ValueFormatSchema>;
export type ValueFormatType = ValueFormat["type"];

/** Keyed by result column name. */
export const ColumnFormatsSchema = z.record(z.string(), ValueFormatSchema);

export type ColumnFormats = z.infer<typeof ColumnFormatsSchema>;

const EMPTY = "—";

// Plain numbers past this go compact ("2.5M"), like a value card's unformatted numbers.
const COMPACT_FROM = 1_000_000;

const fmt = (value: number, options: Intl.NumberFormatOptions) => new Intl.NumberFormat("en-US", options).format(value);

/** Picks the unit per value: "850ms", "2.1s", "4m 12s", "1h 3m", "2d 3h". */
const duration = (ms: number): string => {
  const abs = Math.abs(ms);
  const sign = ms < 0 ? "-" : "";
  if (abs === 0) return "0s";

  const millis = abs < 10 ? Math.round(abs * 10) / 10 : Math.round(abs);
  if (millis < 1000) return `${sign}${millis}ms`;

  const secs = Math.round(abs / 100) / 10;
  if (secs < 60) return `${sign}${secs}s`;

  const pair = (big: number, bigUnit: string, small: number, smallUnit: string) =>
    `${sign}${big}${bigUnit}${small ? ` ${small}${smallUnit}` : ""}`;

  const totalSecs = Math.round(abs / 1000);
  if (totalSecs < 3600) return pair(Math.floor(totalSecs / 60), "m", totalSecs % 60, "s");

  const totalMins = Math.round(abs / 60_000);
  if (totalMins < 24 * 60) return pair(Math.floor(totalMins / 60), "h", totalMins % 60, "m");

  const totalHours = Math.round(abs / 3_600_000);
  return pair(Math.floor(totalHours / 24), "d", totalHours % 24, "h");
};

// Cents, plus enough digits for two significant ones below a dollar: LLM costs are often "$0.0012".
const currency = (value: number) => {
  const abs = Math.abs(value);
  const digits = abs > 0 && abs < 1 ? Math.min(6, Math.max(2, 1 - Math.floor(Math.log10(abs)))) : 2;
  return fmt(value, { style: "currency", currency: "USD", minimumFractionDigits: 2, maximumFractionDigits: digits });
};

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

const bytes = (value: number) => {
  let scaled = Math.abs(value);
  let unit = 0;
  while (scaled >= 1024 && unit < BYTE_UNITS.length - 1) {
    scaled /= 1024;
    unit += 1;
  }
  return `${value < 0 ? "-" : ""}${fmt(scaled, { maximumFractionDigits: unit === 0 ? 0 : 1 })} ${BYTE_UNITS[unit]}`;
};

/**
 * Durations are in seconds, like Laminar's `duration` columns; percents are 0–1 ratios, like
 * `countIf(...) / count()`. `compact` shortens numbers and currency of any size ("1.2K", "$2.5M"),
 * for a value card too small to show the full value; the other formats are already short.
 */
export const formatValue = (value: number, format: ValueFormat, { compact = false } = {}): string => {
  if (!Number.isFinite(value)) return EMPTY;

  switch (format.type) {
    case "number":
      return compact || Math.abs(value) >= COMPACT_FROM
        ? fmt(value, { notation: "compact", maximumFractionDigits: 1 })
        : fmt(value, { maximumFractionDigits: 2 });
    case "duration":
      return duration(value * 1000);
    case "percent":
      return `${fmt(value * 100, { maximumFractionDigits: 1 })}%`;
    case "currency":
      return compact
        ? fmt(value, { style: "currency", currency: "USD", notation: "compact", maximumFractionDigits: 1 })
        : currency(value);
    case "bytes":
      return bytes(value);
  }
};

const NUMERIC = /^-?\d+(\.\d+)?([eE][-+]?\d+)?$/;

// A double round-trips any decimal of up to 15 significant digits.
const MAX_EXACT_DIGITS = 15;

const significantDigits = (numeric: string) =>
  numeric
    .replace(/^-/, "")
    .replace(/[eE].*$/, "")
    .replace(".", "")
    .replace(/^0+/, "")
    .replace(/0+$/, "").length;

/**
 * The number a formatted cell shows, or null for anything else. Numeric strings count: a column
 * the user gave a format is numeric even when ClickHouse quotes it (Int128+, Decimal, `toString`).
 * Strings a double would round (past 15 significant digits) stay null, so they show as written.
 */
export const toFormattableNumber = (value: unknown): number | null => {
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (!NUMERIC.test(trimmed) || significantDigits(trimmed) > MAX_EXACT_DIGITS) return null;
  return Number(trimmed);
};

/** A raw cell under a format: "—" when empty (null, "", NaN), and anything non-numeric as written. */
export const formatCellValue = (value: unknown, format: ValueFormat): string => {
  const number = toFormattableNumber(value);
  if (number !== null) return formatValue(number, format);
  return value == null || value === "" || typeof value === "number" ? EMPTY : String(value);
};

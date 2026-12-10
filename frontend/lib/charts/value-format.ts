import { z } from "zod/v4";

/**
 * A chart value's format, chosen per result column in the chart editor (or set by the CLI and the
 * Laminar agent). Unset keeps each surface's default (compact axis ticks, column-name guesses on
 * value cards and totals). Optional fields are nullish because agent tool calls send null for unset.
 */
const decimals = z.number().int().min(0).max(6).nullish();

export const ValueFormatSchema = z.discriminatedUnion("type", [
  z.object({
    type: z.literal("duration"),
    input: z.enum(["ms", "s"]),
    // Auto picks the unit per value ("850ms", "2.1s", "4m 12s", "1h 3m"); the rest pin one.
    output: z.enum(["auto", "s", "m", "h"]).nullish(),
    decimals,
  }),
  z.object({ type: z.literal("number"), compact: z.boolean().nullish(), decimals }),
  // `percent` values are already 0–100; `ratio` values are 0–1.
  z.object({ type: z.literal("percent"), input: z.enum(["percent", "ratio"]), decimals }),
  z.object({ type: z.literal("currency"), decimals }),
  z.object({ type: z.literal("bytes"), decimals }),
]);

export type ValueFormat = z.infer<typeof ValueFormatSchema>;
export type ValueFormatType = ValueFormat["type"];

/** Keyed by result column name. */
export const ColumnFormatsSchema = z.record(z.string(), ValueFormatSchema);

export type ColumnFormats = z.infer<typeof ColumnFormatsSchema>;

const EMPTY = "—";

const fixed = (value: number, digits: number | null | undefined, maxAuto: number, options?: Intl.NumberFormatOptions) =>
  new Intl.NumberFormat("en-US", {
    ...options,
    ...(digits == null
      ? { minimumFractionDigits: 0, maximumFractionDigits: maxAuto }
      : { minimumFractionDigits: digits, maximumFractionDigits: digits }),
  }).format(value);

const autoDuration = (ms: number): string => {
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

const DURATION_UNITS = {
  s: { ms: 1000, suffix: "s" },
  m: { ms: 60_000, suffix: " min" },
  h: { ms: 3_600_000, suffix: "h" },
};

const BYTE_UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

const bytes = (value: number, digits: number | null | undefined) => {
  let scaled = Math.abs(value);
  let unit = 0;
  while (scaled >= 1024 && unit < BYTE_UNITS.length - 1) {
    scaled /= 1024;
    unit += 1;
  }
  return `${value < 0 ? "-" : ""}${fixed(scaled, unit === 0 ? 0 : digits, 1)} ${BYTE_UNITS[unit]}`;
};

/**
 * `compact` shortens numbers and currency ("1.2K", "$2.5M"), for a value card too small to show
 * the full value; the other formats are already short.
 */
export const formatValue = (value: number, format: ValueFormat, { compact = false } = {}): string => {
  if (!Number.isFinite(value)) return EMPTY;

  switch (format.type) {
    case "duration": {
      const ms = format.input === "s" ? value * 1000 : value;
      const output = format.output ?? "auto";
      if (output === "auto") return autoDuration(ms);
      const unit = DURATION_UNITS[output];
      return `${fixed(ms / unit.ms, format.decimals, 2)}${unit.suffix}`;
    }
    case "number":
      return format.compact || compact
        ? fixed(value, format.decimals, 1, { notation: "compact" })
        : fixed(value, format.decimals, 2);
    case "percent":
      return `${fixed(format.input === "ratio" ? value * 100 : value, format.decimals, 1)}%`;
    case "currency":
      return compact
        ? fixed(value, format.decimals, 1, { style: "currency", currency: "USD", notation: "compact" })
        : fixed(value, format.decimals ?? 2, 2, { style: "currency", currency: "USD" });
    case "bytes":
      return bytes(value, format.decimals);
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

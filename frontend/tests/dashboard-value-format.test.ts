import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { formatSingleValue } from "@/components/chart-builder/charts/format-value";
import { ERROR_SERIES_COLOR, transformDataForBreakdown } from "@/components/chart-builder/charts/utils";
import { formatCellValue, formatValue, type ValueFormatType, ValueFormatSchema } from "@/lib/charts/value-format";
import { durationTicks } from "@/lib/charts/y-ticks";

const DURATION = { type: "duration" } as const;

describe("formatValue", () => {
  const cases: [ValueFormatType, number, string][] = [
    // Durations are seconds; rounding up to the next unit moves to it ("1m", not "60s").
    ["duration", 0, "0s"],
    ["duration", 0.85, "850ms"],
    ["duration", 2.1, "2.1s"],
    ["duration", -1.5, "-1.5s"],
    ["duration", 59.97, "1m"],
    ["duration", 252, "4m 12s"],
    ["duration", 3_780, "1h 3m"],
    ["duration", 93_600, "1d 2h"],
    ["number", 1234.567, "1,234.57"],
    ["number", 2_500_000, "2.5M"],
    ["percent", 0.1234, "12.3%"],
    ["currency", 1234.567, "$1,234.57"],
    ["currency", -3.5, "-$3.50"],
    ["currency", 0.00123, "$0.0012"],
    ["bytes", 512, "512 B"],
    ["bytes", 1536, "1.5 KB"],
    ["bytes", 5 * 1024 ** 3, "5 GB"],
  ];

  it("formats each type", () => {
    for (const [type, value, expected] of cases)
      assert.equal(formatValue(value, { type }), expected, `${type} ${value}`);
    assert.equal(formatValue(1234, { type: "number" }, { compact: true }), "1.2K");
    assert.equal(formatValue(2_500_000, { type: "currency" }, { compact: true }), "$2.5M");
  });

  it("formats cells: numeric strings, a dash when empty, other text as written", () => {
    assert.equal(formatCellValue("90", DURATION), "1m 30s");
    for (const empty of [null, undefined, "", Number.NaN, Infinity])
      assert.equal(formatCellValue(empty, DURATION), "—");
    assert.equal(formatCellValue("n/a", DURATION), "n/a");
    // Past 15 significant digits a double would round it, so it stays as written; padding zeros don't count.
    assert.equal(formatCellValue("123456789012345678901", { type: "number" }), "123456789012345678901");
    assert.equal(formatCellValue("1234.500000000000", { type: "number" }), "1,234.5");
    assert.equal(formatCellValue("1.5e3", { type: "number" }), "1,500");
    assert.equal(formatSingleValue(0.25, "error_rate", false, { type: "percent" }).text, "25%");
  });

  it("parses formats stored with the dropped options", () => {
    assert.deepEqual(ValueFormatSchema.parse({ type: "duration", input: "ms", decimals: 2 }), DURATION);
  });
});

it("durationTicks land on whole units, at most `count` from zero", () => {
  const labels = (max: number) => durationTicks(max, 5).map((secs) => formatValue(secs, DURATION));
  assert.deepEqual(labels(180), ["0s", "1m", "2m", "3m"]);
  assert.deepEqual(labels(126), ["0s", "1m", "2m", "3m"]);
  assert.deepEqual(labels(54 * 60), ["0s", "15m", "30m", "45m", "1h"]);
  assert.deepEqual(labels(70 * 60), ["0s", "1h", "2h"]);
  assert.deepEqual(labels(30 * 3600), ["0s", "1d", "2d"]);
  assert.deepEqual(labels(1.5), ["0s", "500ms", "1s", "1.5s"]);
  assert.deepEqual(labels(40 * 86400), ["0s", "10d", "20d", "30d", "40d"]);
});

it("pins error series to red and keeps the palette's reds for it alone", () => {
  const rows = ["success", "ERROR", ...Array.from({ length: 30 }, (_, i) => `s${i}`)].map((status) => ({
    time: "2026-01-01 00:00:00",
    status,
    n: 1,
  }));
  const { chartConfig } = transformDataForBreakdown(rows, "time", "n", "status");
  const { ERROR: error, success, ...others } = chartConfig;
  assert.equal(error.color, ERROR_SERIES_COLOR);
  assert.equal(success.color, "hsl(var(--chart-1))");
  assert.ok(Object.values(others).every(({ color }) => !/--chart-(4|7)\)/.test(color ?? "")));
});

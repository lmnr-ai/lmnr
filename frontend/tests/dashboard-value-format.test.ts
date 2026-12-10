import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { formatSingleValue } from "@/components/chart-builder/charts/format-value";
import { ERROR_SERIES_COLOR, transformDataForBreakdown } from "@/components/chart-builder/charts/utils";
import { formatCellValue, formatValue, toFormattableNumber, ValueFormatSchema } from "@/lib/charts/value-format";
import { durationTicks } from "@/lib/charts/y-ticks";

const DURATION = { type: "duration" } as const;

describe("formatValue", () => {
  it("reads durations as seconds and picks a unit per value", () => {
    assert.equal(formatValue(0, DURATION), "0s");
    assert.equal(formatValue(0.85, DURATION), "850ms");
    assert.equal(formatValue(2.1, DURATION), "2.1s");
    assert.equal(formatValue(252, DURATION), "4m 12s");
    assert.equal(formatValue(240, DURATION), "4m");
    assert.equal(formatValue(3_780, DURATION), "1h 3m");
    assert.equal(formatValue(3_240, DURATION), "54m");
    assert.equal(formatValue(93_600, DURATION), "1d 2h");
    assert.equal(formatValue(-1.5, DURATION), "-1.5s");
    // Rounding up to the next unit moves to it, rather than "60s" or "1000ms".
    assert.equal(formatValue(59.97, DURATION), "1m");
    assert.equal(formatValue(0.9997, DURATION), "1s");
  });

  it("formats numbers, compact from a million", () => {
    assert.equal(formatValue(1234.567, { type: "number" }), "1,234.57");
    assert.equal(formatValue(999_999, { type: "number" }), "999,999");
    assert.equal(formatValue(2_500_000, { type: "number" }), "2.5M");
    assert.equal(formatValue(1234, { type: "number" }, { compact: true }), "1.2K");
  });

  it("reads percents as 0–1 ratios", () => {
    assert.equal(formatValue(0.1234, { type: "percent" }), "12.3%");
    assert.equal(formatValue(1, { type: "percent" }), "100%");
  });

  it("formats USD, with two significant digits below a dollar", () => {
    assert.equal(formatValue(3.5, { type: "currency" }), "$3.50");
    assert.equal(formatValue(1234.567, { type: "currency" }), "$1,234.57");
    assert.equal(formatValue(-3.5, { type: "currency" }), "-$3.50");
    assert.equal(formatValue(0.5, { type: "currency" }), "$0.50");
    assert.equal(formatValue(0.00123, { type: "currency" }), "$0.0012");
    assert.equal(formatValue(0, { type: "currency" }), "$0.00");
    assert.equal(formatValue(2_500_000, { type: "currency" }, { compact: true }), "$2.5M");
  });

  it("scales bytes", () => {
    assert.equal(formatValue(512, { type: "bytes" }), "512 B");
    assert.equal(formatValue(1536, { type: "bytes" }), "1.5 KB");
    assert.equal(formatValue(5 * 1024 ** 3, { type: "bytes" }), "5 GB");
  });

  it("parses stored formats from before the options were dropped", () => {
    assert.deepEqual(ValueFormatSchema.parse({ type: "duration", input: "ms", output: "auto" }), DURATION);
  });

  it("formats numeric strings, not other values", () => {
    assert.equal(toFormattableNumber("1500"), 1500);
    assert.equal(toFormattableNumber("-1.5e3"), -1500);
    assert.equal(toFormattableNumber("gpt-4"), null);
    assert.equal(toFormattableNumber(Number.NaN), null);
  });

  it("shows empty cells as a dash and other text as written", () => {
    for (const empty of [null, undefined, "", Number.NaN, Number.POSITIVE_INFINITY]) {
      assert.equal(formatCellValue(empty, DURATION), "—");
    }
    assert.equal(formatCellValue("90", DURATION), "1m 30s");
    assert.equal(formatCellValue("n/a", DURATION), "n/a");
  });

  it("leaves numeric strings a double would round as written", () => {
    assert.equal(toFormattableNumber("123456789012345"), 123456789012345);
    assert.equal(toFormattableNumber("123456789012345678901"), null);
    assert.equal(toFormattableNumber("1234567890.1234567890"), null);
    assert.equal(toFormattableNumber("100000000000000000000"), 1e20);
    assert.equal(
      formatSingleValue("123456789012345678901", "n", false, { type: "number" }).text,
      "123456789012345678901"
    );
  });
});

describe("formatSingleValue with a format", () => {
  it("replaces the column-name guess", () => {
    assert.equal(formatSingleValue(0.25, "error_rate", false, { type: "percent" }).text, "25%");
    assert.equal(formatSingleValue("3240", "p90", false, DURATION).text, "54m");
    assert.equal(formatSingleValue(0.25, "error_rate").text, "0.25");
  });

  it("leaves text and empty values alone", () => {
    assert.deepEqual(formatSingleValue("gpt-4o", "model", false, DURATION), { kind: "text", text: "gpt-4o" });
    assert.equal(formatSingleValue(null, "p90", false, DURATION).kind, "empty");
  });
});

describe("series colors", () => {
  const rows = (statuses: string[]) => statuses.map((status) => ({ time: "2026-01-01 00:00:00", status, n: 1 }));
  const colors = (statuses: string[]) => {
    const { chartConfig } = transformDataForBreakdown(rows(statuses), "time", "n", "status");
    return Object.fromEntries(Object.entries(chartConfig).map(([key, value]) => [key, value.color]));
  };

  it("pins error to red in any case and position", () => {
    assert.equal(colors(["error", "success"]).error, ERROR_SERIES_COLOR);
    assert.equal(colors(["success", "ERROR"]).ERROR, ERROR_SERIES_COLOR);
  });

  it("gives other series the palette without its reds", () => {
    const palette = colors(["error", "success", ...Array.from({ length: 30 }, (_, i) => `s${i}`)]);
    assert.equal(palette.success, "hsl(var(--chart-1))");
    const others = Object.entries(palette).filter(([key]) => key !== "error");
    assert.ok(others.every(([, color]) => color !== "hsl(var(--chart-4))" && color !== "hsl(var(--chart-7))"));
  });
});

describe("durationTicks", () => {
  const labels = (maxMs: number) => durationTicks(maxMs, 5).map((ms) => formatValue(ms / 1000, DURATION));

  it("ticks on whole units of what each label prints", () => {
    assert.deepEqual(labels(3 * 60_000), ["0s", "1m", "2m", "3m"]);
    assert.deepEqual(labels(2.1 * 60_000), ["0s", "1m", "2m", "3m"]);
    assert.deepEqual(labels(54 * 60_000), ["0s", "15m", "30m", "45m", "1h"]);
    assert.deepEqual(labels(70 * 60_000), ["0s", "1h", "2h"]);
    assert.deepEqual(labels(30 * 3_600_000), ["0s", "1d", "2d"]);
    assert.deepEqual(labels(1_500), ["0s", "500ms", "1s", "1.5s"]);
    assert.deepEqual(labels(40), ["0s", "10ms", "20ms", "30ms", "40ms"]);
  });

  it("covers the max with at most `count` ticks", () => {
    for (const max of [0.3, 7, 999, 45_000, 359_743, 5.4 * 3_600_000, 40 * 86_400_000]) {
      const ticks = durationTicks(max, 5);
      assert.ok(ticks.length <= 5 && ticks.length >= 2, `${max}: ${ticks}`);
      assert.ok(ticks.at(-1)! >= max, `${max}: ${ticks}`);
      assert.equal(ticks[0], 0);
    }
  });
});

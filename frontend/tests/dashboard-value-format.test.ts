import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { formatSingleValue } from "@/components/chart-builder/charts/format-value";
import { ERROR_SERIES_COLOR, transformDataForBreakdown } from "@/components/chart-builder/charts/utils";
import { formatValue, toFormattableNumber } from "@/lib/charts/value-format";
import { durationTicks } from "@/lib/charts/y-ticks";

describe("formatValue", () => {
  it("picks a duration unit per value", () => {
    const ms = { type: "duration", input: "ms" } as const;
    assert.equal(formatValue(0, ms), "0s");
    assert.equal(formatValue(850, ms), "850ms");
    assert.equal(formatValue(2_100, ms), "2.1s");
    assert.equal(formatValue(252_000, ms), "4m 12s");
    assert.equal(formatValue(240_000, ms), "4m");
    assert.equal(formatValue(3_780_000, ms), "1h 3m");
    assert.equal(formatValue(3_240_000, ms), "54m");
    assert.equal(formatValue(93_600_000, ms), "1d 2h");
    assert.equal(formatValue(-1_500, ms), "-1.5s");
    // Rounding up to the next unit moves to it, rather than "60s" or "1000ms".
    assert.equal(formatValue(59_970, ms), "1m");
    assert.equal(formatValue(999.7, ms), "1s");
    assert.equal(formatValue(2.1, { type: "duration", input: "s" }), "2.1s");
  });

  it("pins a duration unit", () => {
    assert.equal(formatValue(90, { type: "duration", input: "s", output: "m" }), "1.5 min");
    assert.equal(formatValue(5_400_000, { type: "duration", input: "ms", output: "h", decimals: 2 }), "1.50h");
    assert.equal(formatValue(1234, { type: "duration", input: "ms", output: "s" }), "1.23s");
  });

  it("formats numbers plain or compact", () => {
    assert.equal(formatValue(1234567.891, { type: "number" }), "1,234,567.89");
    assert.equal(formatValue(1234.5, { type: "number", decimals: 2 }), "1,234.50");
    assert.equal(formatValue(1234, { type: "number", compact: true }), "1.2K");
    assert.equal(formatValue(1234, { type: "number" }, { compact: true }), "1.2K");
  });

  it("formats percents from 0–100 or a ratio", () => {
    assert.equal(formatValue(12.34, { type: "percent", input: "percent" }), "12.3%");
    assert.equal(formatValue(0.1234, { type: "percent", input: "ratio", decimals: 2 }), "12.34%");
  });

  it("formats USD", () => {
    assert.equal(formatValue(3.5, { type: "currency" }), "$3.50");
    assert.equal(formatValue(-3.5, { type: "currency" }), "-$3.50");
    assert.equal(formatValue(0.00123, { type: "currency", decimals: 4 }), "$0.0012");
    assert.equal(formatValue(2_500_000, { type: "currency" }, { compact: true }), "$2.5M");
  });

  it("scales bytes", () => {
    assert.equal(formatValue(512, { type: "bytes" }), "512 B");
    assert.equal(formatValue(1536, { type: "bytes" }), "1.5 KB");
    assert.equal(formatValue(5 * 1024 ** 3, { type: "bytes" }), "5 GB");
    assert.equal(formatValue(5 * 1024 ** 2, { type: "bytes", decimals: 1 }), "5.0 MB");
  });

  it("formats numeric strings, not other values", () => {
    assert.equal(toFormattableNumber("1500"), 1500);
    assert.equal(toFormattableNumber("-1.5e3"), -1500);
    assert.equal(toFormattableNumber("gpt-4"), null);
    assert.equal(toFormattableNumber(Number.NaN), null);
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
  const ms = { type: "duration", input: "ms" } as const;

  it("replaces the column-name guess", () => {
    assert.equal(formatSingleValue(3_240_000, "p90_duration", false, ms).text, "54m");
    assert.equal(formatSingleValue("3240000", "p90", false, ms).text, "54m");
    assert.equal(formatSingleValue(3_240_000, "p90_duration").text, "900h");
  });

  it("leaves text and empty values alone", () => {
    assert.deepEqual(formatSingleValue("gpt-4o", "model", false, ms), { kind: "text", text: "gpt-4o" });
    assert.equal(formatSingleValue(null, "p90", false, ms).kind, "empty");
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
  const labels = (maxMs: number) =>
    durationTicks(maxMs, 5).map((ms) => formatValue(ms, { type: "duration", input: "ms" }));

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

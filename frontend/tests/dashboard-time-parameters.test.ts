import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { convertToTimeParameters } from "@/lib/time";

describe("dashboard time parameters", () => {
  it("preserves fractional relative hours and rejects partial numbers", () => {
    const { start_time, end_time } = convertToTimeParameters({ pastHours: "0.5" });
    const toEpoch = (date: string) => Date.parse(date.replace(" ", "T") + "Z");
    assert.equal(toEpoch(end_time) - toEpoch(start_time), 30 * 60_000);
    assert.throws(() => convertToTimeParameters({ pastHours: "2abc" }), /positive number/);
  });

  it("selects the wider grouping immediately above the interval boundaries", () => {
    const startTime = "2026-01-01T00:00:00Z";
    const interval = (endTime: string) => convertToTimeParameters({ startTime, endTime }).interval_unit;
    assert.equal(interval("2026-01-01T01:00:00Z"), "MINUTE");
    assert.equal(interval("2026-01-01T01:00:01Z"), "HOUR");
    assert.equal(interval("2026-01-08T00:00:00Z"), "HOUR");
    assert.equal(interval("2026-01-08T00:00:01Z"), "DAY");
  });
});

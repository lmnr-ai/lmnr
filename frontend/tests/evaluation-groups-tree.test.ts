import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildDaySections,
  buildGroupTree,
  dayRange,
  filterGroups,
  formatDayLabel,
  splitGroupPath,
  type GroupTreeNode,
} from "@/components/evaluations/groups-list/tree";

const item = (groupId: string, lastEvaluationCreatedAt: string, runCount = 1) => ({
  groupId,
  lastEvaluationCreatedAt,
  runCount,
});

// name → children names, leaves as `name*`
const shape = (nodes: GroupTreeNode[]): unknown[] =>
  nodes.map((n) => (n.children.length === 0 ? `${n.name}*` : { [n.name]: shape(n.children) }));

describe("evaluation groups tree", () => {
  it("nests `/`-separated group ids into folders", () => {
    const tree = buildGroupTree(
      [
        item("nightly/yarik", "2026-12-07T01:00:00Z"),
        item("daily/olzhas/yarik-1", "2026-12-07T03:00:00Z"),
        item("daily/olzhas/yarik-2", "2026-12-07T02:00:00Z"),
      ],
      { sortBy: "activity", nested: true }
    );
    assert.deepEqual(shape(tree), [{ daily: [{ olzhas: ["yarik-1*", "yarik-2*"] }] }, { nightly: ["yarik*"] }]);
  });

  it("aggregates run counts and latest activity onto folders", () => {
    const [daily] = buildGroupTree(
      [item("daily/a", "2026-12-06T00:00:00.000Z", 2), item("daily/b", "2026-12-07T00:00:00.000Z", 3)],
      { sortBy: "activity", nested: true }
    );
    assert.equal(daily.runCount, 5);
    assert.equal(daily.lastEvaluationCreatedAt, "2026-12-07T00:00:00.000Z");
  });

  it("sorts by name with folders first and numeric collation", () => {
    const tree = buildGroupTree(
      [
        item("run-10", "2026-12-07T05:00:00Z"),
        item("run-9", "2026-12-07T04:00:00Z"),
        item("z/x", "2026-12-01T00:00:00Z"),
      ],
      { sortBy: "name", nested: true }
    );
    assert.deepEqual(shape(tree), [{ z: ["x*"] }, "run-9*", "run-10*"]);
  });

  it("keeps a group that is also a folder prefix on the folder node", () => {
    const [daily] = buildGroupTree(
      [item("daily", "2026-12-07T00:00:00Z"), item("daily/olzhas", "2026-12-07T01:00:00Z")],
      { sortBy: "activity", nested: true }
    );
    assert.deepEqual(
      daily.groups.map((g) => g.groupId),
      ["daily"]
    );
    assert.deepEqual(shape(daily.children), ["olzhas*"]);
  });

  it("keeps a flat list of full group ids when not nested", () => {
    const tree = buildGroupTree(
      [item("nightly/yarik", "2026-12-07T01:00:00Z"), item("daily/olzhas/yarik-1", "2026-12-07T03:00:00Z")],
      { sortBy: "activity", nested: false }
    );
    assert.deepEqual(shape(tree), ["daily/olzhas/yarik-1*", "nightly/yarik*"]);
  });

  it("drops empty path segments", () => {
    assert.deepEqual(splitGroupPath("/a//b/"), ["a", "b"]);
    assert.deepEqual(splitGroupPath("/"), ["/"]);
  });

  it("filters by case-insensitive substring of the full path", () => {
    const groups = [item("daily/Olzhas/x", ""), item("nightly/yarik", "")];
    assert.deepEqual(
      filterGroups(groups, "olz").map((g) => g.groupId),
      ["daily/Olzhas/x"]
    );
    assert.equal(filterGroups(groups, "  ").length, 2);
  });
});

describe("evaluation groups by day", () => {
  it("regroups per-group day buckets into day sections, latest first", () => {
    const sections = buildDaySections([
      {
        groupId: "a",
        lastEvaluationCreatedAt: "2026-12-07T10:00:00.000Z",
        firstEvaluationCreatedAt: "2026-12-06T10:00:00.000Z",
        runCount: 3,
        days: [
          { day: "2026-12-07", lastEvaluationCreatedAt: "2026-12-07T10:00:00.000Z", runCount: 2 },
          { day: "2026-12-06", lastEvaluationCreatedAt: "2026-12-06T10:00:00.000Z", runCount: 1 },
        ],
      },
      {
        groupId: "b",
        lastEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
        firstEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
        runCount: 1,
        days: [{ day: "2026-12-06", lastEvaluationCreatedAt: "2026-12-06T12:00:00.000Z", runCount: 1 }],
      },
    ]);
    assert.deepEqual(
      sections.map((s) => [s.day, s.items.map((i) => `${i.groupId}:${i.runCount}`)]),
      [
        ["2026-12-07", ["a:2"]],
        ["2026-12-06", ["a:1", "b:1"]],
      ]
    );
  });

  it("labels today, yesterday, this year and older days", () => {
    const now = new Date(2026, 11, 7, 15, 0);
    assert.equal(formatDayLabel("2026-12-07", now), "Today");
    assert.equal(formatDayLabel("2026-12-06", now), "Yesterday");
    assert.equal(formatDayLabel("2026-12-01", now), "Tue, Dec 1");
    assert.equal(formatDayLabel("2025-12-01", now), "Dec 1, 2025");
    assert.equal(formatDayLabel("garbage", now), "garbage");
  });

  it("turns a day into local-midnight bounds with an exclusive end", () => {
    const range = dayRange("2026-12-07");
    assert.ok(range);
    assert.equal(range.startTime, new Date(2026, 11, 7).toISOString());
    assert.equal(range.endTime, new Date(2026, 11, 8).toISOString());
    assert.equal(dayRange("2026-13-45"), null);
    assert.equal(dayRange(null), null);
  });
});

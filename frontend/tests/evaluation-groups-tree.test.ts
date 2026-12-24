import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildDaySections,
  buildGroupTree,
  dayRange,
  filterGroups,
  formatDayLabel,
  recentDayStarts,
  selectedSectionKey,
  splitGroupPath,
  toDayParam,
  toSectionKey,
  type GroupTreeNode,
} from "@/components/evaluations/groups-list/tree";
import { OLDER_SECTION } from "@/lib/evaluation/days";

const item = (groupId: string, lastEvaluationCreatedAt: string, runCount = 1) => ({
  groupId,
  lastEvaluationCreatedAt,
  firstEvaluationCreatedAt: lastEvaluationCreatedAt,
  runCount,
});

// name → children names, leaves as `name*`
const shape = (nodes: GroupTreeNode[]): unknown[] =>
  nodes.map((n) => (n.kind === "group" ? `${n.name}*` : { [n.name]: shape(n.children) }));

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

  it("carries the latest activity onto folders", () => {
    const [daily] = buildGroupTree(
      [item("daily/a", "2026-12-06T00:00:00.000Z", 2), item("daily/b", "2026-12-07T00:00:00.000Z", 3)],
      { sortBy: "activity", nested: true }
    );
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

  it("puts a group that is also a folder prefix beside its folder", () => {
    const tree = buildGroupTree([item("daily", "2026-12-07T00:00:00Z"), item("daily/olzhas", "2026-12-07T01:00:00Z")], {
      sortBy: "activity",
      nested: true,
    });
    assert.deepEqual(shape(tree), [{ daily: ["olzhas*"] }, "daily*"]);
  });

  it("sorts a prefix group on its own activity and name, not its folder's", () => {
    const items = [
      item("agent/support", "2026-12-07T10:00:00Z"),
      item("agent/support/refund", "2026-12-07T12:00:00Z"),
      item("agent/billing", "2026-12-07T11:00:00Z"),
      item("agent/alpha", "2026-12-07T09:00:00Z"),
    ];
    const agent = (sortBy: "activity" | "name") => shape(buildGroupTree(items, { sortBy, nested: true }))[0];
    assert.deepEqual(agent("activity"), { agent: [{ support: ["refund*"] }, "billing*", "support*", "alpha*"] });
    assert.deepEqual(agent("name"), { agent: [{ support: ["refund*"] }, "alpha*", "billing*", "support*"] });
  });

  it("labels ids that collapse to the same path with their full ids", () => {
    const tree = buildGroupTree([item("a/b", "2026-12-07T01:00:00Z"), item("a//b", "2026-12-07T00:00:00Z")], {
      sortBy: "activity",
      nested: true,
    });
    assert.deepEqual(shape(tree), [{ a: ["a/b*", "a//b*"] }]);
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
  const now = new Date(2026, 11, 7, 15, 0);
  const group = (groupId: string, days: [string, number][]) => ({
    groupId,
    lastEvaluationCreatedAt: `${days[0][0]}T10:00:00.000Z`,
    firstEvaluationCreatedAt: `${days[days.length - 1][0]}T10:00:00.000Z`,
    runCount: days.reduce((sum, [, n]) => sum + n, 0),
    days: days.map(([day, runCount]) => ({
      day,
      lastEvaluationCreatedAt: `${day}T10:00:00.000Z`,
      firstEvaluationCreatedAt: `${day}T10:00:00.000Z`,
      runCount,
    })),
  });

  it("keeps the recent days separate and merges earlier ones into Older", () => {
    const sections = buildDaySections(
      [
        group("a", [
          ["2026-12-07", 1],
          ["2026-12-05", 2],
          ["2026-12-04", 3],
          ["2026-11-01", 4],
        ]),
        group("b", [["2026-12-01", 1]]),
      ],
      now
    );
    assert.deepEqual(
      sections.map((s) => [
        s.day,
        s.items.map((i) => `${i.groupId}:${i.runCount}:${i.lastEvaluationCreatedAt.slice(0, 10)}`),
      ]),
      [
        ["2026-12-07", ["a:1:2026-12-07"]],
        ["2026-12-05", ["a:2:2026-12-05"]],
        [OLDER_SECTION, ["a:7:2026-12-04", "b:1:2026-12-01"]],
      ]
    );
    assert.equal(toSectionKey("2026-12-05", now), "2026-12-05");
    assert.equal(toSectionKey("2026-12-04", now), OLDER_SECTION);
    assert.equal(toSectionKey(OLDER_SECTION, now), OLDER_SECTION);
  });

  it("gives Older an open start that ends where the recent days begin", () => {
    assert.deepEqual(dayRange(OLDER_SECTION, now), { endTime: new Date(2026, 11, 5).toISOString() });
    assert.equal(formatDayLabel(OLDER_SECTION, now), "Older");
  });

  it("sends the groups API the same day bounds the table is scoped by", () => {
    const starts = recentDayStarts(now);
    assert.deepEqual(
      starts,
      ["2026-12-08", "2026-12-07", "2026-12-06", "2026-12-05"].map((day) => dayRange(day, now)?.startTime)
    );
    // Today's bucket ends where its table range does; a run past it keeps its own day.
    assert.equal(starts[0], dayRange("2026-12-07", now)?.endTime);
    assert.equal(toSectionKey("2026-12-08", now), "2026-12-08");
    assert.equal(starts.at(-1), dayRange(OLDER_SECTION, now)?.endTime);
  });

  it("regroups per-group day buckets into day sections, latest first", () => {
    const sections = buildDaySections(
      [
        {
          groupId: "a",
          lastEvaluationCreatedAt: "2026-12-07T10:00:00.000Z",
          firstEvaluationCreatedAt: "2026-12-06T10:00:00.000Z",
          runCount: 3,
          days: [
            {
              day: "2026-12-07",
              lastEvaluationCreatedAt: "2026-12-07T10:00:00.000Z",
              firstEvaluationCreatedAt: "2026-12-07T10:00:00.000Z",
              runCount: 2,
            },
            {
              day: "2026-12-06",
              lastEvaluationCreatedAt: "2026-12-06T10:00:00.000Z",
              firstEvaluationCreatedAt: "2026-12-06T10:00:00.000Z",
              runCount: 1,
            },
          ],
        },
        {
          groupId: "b",
          lastEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
          firstEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
          runCount: 1,
          days: [
            {
              day: "2026-12-06",
              lastEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
              firstEvaluationCreatedAt: "2026-12-06T12:00:00.000Z",
              runCount: 1,
            },
          ],
        },
      ],
      now
    );
    assert.deepEqual(
      sections.map((s) => [s.day, s.items.map((i) => `${i.groupId}:${i.runCount}`)]),
      [
        ["2026-12-07", ["a:2"]],
        ["2026-12-06", ["a:1", "b:1"]],
      ]
    );
  });

  it("labels today, yesterday, this year and older days", () => {
    assert.equal(formatDayLabel("2026-12-07", now), "Today");
    assert.equal(formatDayLabel("2026-12-06", now), "Yesterday");
    assert.equal(formatDayLabel("2026-12-01", now), "Tue, Dec 1");
    assert.equal(formatDayLabel("2025-12-01", now), "Dec 1, 2025");
    assert.equal(formatDayLabel("garbage", now), "garbage");
  });

  it("turns a day into local-midnight bounds with an exclusive end", () => {
    const range = dayRange("2026-12-07");
    assert.ok(range?.startTime);
    assert.equal(range.startTime, new Date(2026, 11, 7).toISOString());
    assert.equal(range.endTime, new Date(2026, 11, 8).toISOString());
    assert.equal(dayRange("2026-13-45"), null);
    assert.equal(dayRange(null), null);
  });

  it("puts a section in the URL as its UTC start instant and reads it back", () => {
    const param = toDayParam("2026-12-06");
    assert.equal(param, new Date(2026, 11, 6).toISOString());
    assert.deepEqual(dayRange(param, now), dayRange("2026-12-06", now));
    assert.equal(selectedSectionKey([], "a", param, now), "2026-12-06");
    assert.equal(toDayParam(OLDER_SECTION), OLDER_SECTION);
    assert.equal(selectedSectionKey([], "a", OLDER_SECTION, now), OLDER_SECTION);
    assert.equal(selectedSectionKey([], "a", toDayParam("2026-11-20"), now), OLDER_SECTION);
    assert.equal(selectedSectionKey([], "a", "garbage", now), null);
  });

  it("scopes a day shared from another time zone to the sender's window", () => {
    // The sender's midnight, 9h into the receiver's day.
    const start = new Date(2026, 11, 6, 9).toISOString();
    assert.deepEqual(dayRange(start, now), {
      startTime: start,
      endTime: new Date(2026, 11, 7, 9).toISOString(),
    });
    assert.equal(selectedSectionKey([], "a", start, now), "2026-12-06");
    // Starting 23h into the receiver's Dec 5, the window is almost all of their Dec 6.
    assert.equal(selectedSectionKey([], "a", new Date(2026, 11, 5, 23).toISOString(), now), "2026-12-06");
  });

  it("selects the section holding the group's runs from a window that spans two local days", () => {
    // 8h into Dec 6 through 8h into Dec 7: the midpoint is on Dec 6.
    const start = new Date(2026, 11, 6, 8).toISOString();
    const at = (day: number, ...hours: number[]) => {
      const times = hours.map((hour) => new Date(2026, 11, day, hour).toISOString());
      return {
        day: `2026-12-0${day}`,
        lastEvaluationCreatedAt: times[times.length - 1],
        firstEvaluationCreatedAt: times[0],
        runCount: times.length,
      };
    };
    const selectFrom = (from: string, ...days: ReturnType<typeof at>[]) =>
      selectedSectionKey(buildDaySections([{ ...group("a", [["2026-12-07", 1]]), days }], now), "a", from, now);
    const select = (...days: ReturnType<typeof at>[]) => selectFrom(start, ...days);

    assert.equal(select(at(6, 10)), "2026-12-06");
    assert.equal(select(at(7, 3)), "2026-12-07");
    assert.equal(select(at(7, 3), at(6, 10)), "2026-12-06");
    // Dec 6 runs all before the window.
    assert.equal(select(at(7, 3), at(6, 2)), "2026-12-07");
    // Dec 7 runs on both sides of the window's end.
    assert.equal(select(at(7, 3, 12), at(6, 2)), "2026-12-07");
    // No runs in the window.
    assert.equal(select(at(7, 12), at(6, 2)), "2026-12-06");
    assert.equal(select(), "2026-12-06");

    // 16h into Dec 5 through 16h into Dec 6: the midpoint is on Dec 6, the later day.
    const late = new Date(2026, 11, 5, 16).toISOString();
    // Dec 6 has runs in the window and after it, so it wins over Dec 5.
    assert.equal(selectFrom(late, at(6, 10, 20), at(5, 18)), "2026-12-06");
    // Dec 6 runs all after the window.
    assert.equal(selectFrom(late, at(6, 20), at(5, 18)), "2026-12-05");
  });
});

import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type EventCluster } from "@/lib/actions/clusters/types";
import { hideUnshownClusters, isShownCluster } from "@/lib/actions/clusters/visibility";

const cluster = (id: string, level: number, parentId: string | null = null): EventCluster => ({
  id,
  name: id,
  parentId,
  level,
  numChildrenClusters: 0,
  numEvents: 1,
  createdAt: "",
  updatedAt: "",
});

describe("isShownCluster", () => {
  it("shows five events whatever their severity", () => {
    assert.equal(isShownCluster(5, 0), true);
    assert.equal(isShownCluster(4, 0), false);
  });

  it("shows fewer when the mean severity rounds to critical", () => {
    assert.equal(isShownCluster(2, 1.5), true);
    assert.equal(isShownCluster(3, 4 / 3), false);
    assert.equal(isShownCluster(1, 2), true);
  });
});

describe("hideUnshownClusters", () => {
  it("keeps shown L1s and their ancestors, and drops parents left with none", () => {
    const clusters = [
      cluster("theme", 2),
      cluster("quiet-theme", 2),
      cluster("shown", 1, "theme"),
      cluster("hidden", 1, "theme"),
      cluster("hidden-too", 1, "quiet-theme"),
      cluster("root-shown", 1),
      cluster("top", 3),
      cluster("mid", 2, "top"),
      cluster("deep", 1, "mid"),
    ];
    const kept = hideUnshownClusters(clusters, new Set(["shown", "root-shown", "deep"]));
    assert.deepEqual(
      kept.map((c) => c.id),
      ["theme", "shown", "root-shown", "top", "mid", "deep"]
    );
  });

  it("survives a cyclic parent chain", () => {
    const clusters = [cluster("a", 1, "b"), cluster("b", 2, "a")];
    assert.deepEqual(
      hideUnshownClusters(clusters, new Set(["a"])).map((c) => c.id),
      ["a", "b"]
    );
  });
});

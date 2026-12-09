import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { isShownCluster } from "@/lib/actions/clusters/visibility";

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

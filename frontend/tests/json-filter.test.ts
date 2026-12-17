import assert from "node:assert/strict";
import { test } from "node:test";

import { chJsonKeyValueCondition, parseJsonFilterValue } from "@/lib/actions/common/json-filter";
import { Operator } from "@/lib/actions/common/operators";

test("parseJsonFilterValue splits on the first =", () => {
  assert.deepEqual(parseJsonFilterValue("source=ui"), { key: "source", value: "ui" });
  assert.deepEqual(parseJsonFilterValue("expr=a=b"), { key: "expr", value: "a=b" });
});

test("parseJsonFilterValue rejects a missing half", () => {
  assert.equal(parseJsonFilterValue("source="), null);
  assert.equal(parseJsonFilterValue("=ui"), null);
  assert.equal(parseJsonFilterValue("source"), null);
});

test("chJsonKeyValueCondition negates the whole match for !=", () => {
  const eq = chJsonKeyValueCondition("metadata", "p0", Operator.Eq);
  assert.equal(chJsonKeyValueCondition("metadata", "p0", Operator.Ne), `NOT ifNull(${eq}, false)`);
  assert.match(eq, /^\(simpleJSONExtractString\(metadata, \{p0_key:String\}\) = \{p0_val:String\} OR .*\)$/);
});

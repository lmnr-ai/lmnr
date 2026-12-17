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

test("chJsonKeyValueCondition: != needs the key, not includes needs a list", () => {
  const eq = chJsonKeyValueCondition("metadata", "p0", Operator.Eq);
  const includes = chJsonKeyValueCondition("metadata", "p0", Operator.Includes);
  assert.equal(
    chJsonKeyValueCondition("metadata", "p0", Operator.Ne),
    `(simpleJSONHas(ifNull(metadata, ''), {p0_key:String}) AND NOT ${eq})`
  );
  assert.equal(includes, "has(JSONExtract(ifNull(metadata, ''), {p0_key:String}, 'Array(String)'), {p0_val:String})");
  assert.equal(
    chJsonKeyValueCondition("metadata", "p0", Operator.NotIncludes),
    `(JSONType(ifNull(metadata, ''), {p0_key:String}) = 'Array' AND NOT ${includes})`
  );
});

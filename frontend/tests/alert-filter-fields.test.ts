import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { alertFilterProblem } from "@/lib/actions/alerts/filter-fields";
import { type Filter } from "@/lib/actions/common/filter-schemas";
import { type SignalField } from "@/lib/signals/fields";

const fields: SignalField[] = [
  { name: "level", type: "enum", options: [{ value: "low" }, { value: "high", description: "users notice" }] },
  {
    name: "quality",
    type: "score",
    options: [{ description: "bad" }, { description: "fine" }, { description: "good" }],
  },
  { name: "ok", type: "boolean" },
];
const where = (column: string, operator: string, value: string | number) =>
  [[{ column, operator, value } as Filter]] as Filter[][];

describe("alert filters on signal fields", () => {
  it("take enum options and numeric scores", () => {
    assert.equal(alertFilterProblem(where("level", "eq", "high"), fields), null);
    assert.equal(alertFilterProblem(where("quality", "lt", "2"), fields), null);
    assert.equal(alertFilterProblem(where("quality", "gte", 1), fields), null);
    assert.equal(alertFilterProblem(where("ok", "eq", "true"), fields), null);
  });

  it("reject what can never match the payload", () => {
    assert.match(alertFilterProblem(where("severity", "eq", "high"), fields)!, /not a field.*level, ok, quality/);
    assert.match(
      alertFilterProblem(where("level", "eq", "medium"), fields)!,
      /not an option of "level"; options: low, high/
    );
    assert.match(alertFilterProblem(where("quality", "gt", "good"), fields)!, /score, so its value must be a number/);
    assert.match(alertFilterProblem([[]], fields)!, /at least one condition/);
  });
});

import assert from "node:assert/strict";
import { it } from "node:test";

import { getEvaluationGroupRuns } from "@/lib/actions/evaluation/group-runs";

it("loads the complete evaluation group without fetching metadata for every run", () => {
  const { sql, params } = getEvaluationGroupRuns("project", "group").toSQL();
  const projection = sql.slice(0, sql.indexOf(" from "));

  assert.doesNotMatch(projection, /metadata|\*/);
  for (const column of ["id", "name", "created_at", "group_id"]) {
    assert.ok(projection.includes(`"${column}"`));
  }
  assert.deepEqual(params, ["project", "group"]);
  assert.match(sql, /order by .*"created_at" desc/);
  assert.doesNotMatch(sql, /\blimit\b/);
});

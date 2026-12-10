import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { parseOrRawForExport } from "@/lib/export-parse";
import { tryParseJson } from "@/lib/utils";

describe("parseOrRawForExport", () => {
  it("preserves valid JSON values, including null and falsy scalars", () => {
    assert.strictEqual(parseOrRawForExport("null"), null);
    assert.strictEqual(parseOrRawForExport("false"), false);
    assert.strictEqual(parseOrRawForExport("0"), 0);
    assert.strictEqual(parseOrRawForExport('""'), "");
    assert.deepStrictEqual(parseOrRawForExport('[1,"a",null]'), [1, "a", null]);
    assert.deepStrictEqual(parseOrRawForExport('{"a":1,"b":[true,null]}'), { a: 1, b: [true, null] });
    assert.strictEqual(parseOrRawForExport('"null"'), "null");
    assert.strictEqual(parseOrRawForExport("123"), 123);
  });

  it("falls back to raw text only when JSON parsing fails", () => {
    assert.strictEqual(parseOrRawForExport("not json"), "not json");
    assert.strictEqual(parseOrRawForExport(""), "");
    assert.strictEqual(parseOrRawForExport("{broken"), "{broken");
  });

  it("maps a serialized row: null fields stay null, non-JSON stays raw", () => {
    const trial = { data: "null", target: "false", executorOutput: "0", scores: '{"acc":0.5,"score":null}' };
    assert.deepStrictEqual(
      {
        data: parseOrRawForExport(trial.data),
        target: parseOrRawForExport(trial.target),
        executorOutput: parseOrRawForExport(trial.executorOutput),
        scores: parseOrRawForExport(trial.scores),
      },
      { data: null, target: false, executorOutput: 0, scores: { acc: 0.5, score: null } }
    );
  });

  it("leaves shared tryParseJson contract unchanged", () => {
    assert.strictEqual(tryParseJson("null"), null);
    assert.strictEqual(tryParseJson("not json"), null);
    assert.strictEqual(tryParseJson(""), null);
  });
});

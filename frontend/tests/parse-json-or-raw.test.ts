import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { parseJsonOrRaw } from "@/lib/utils";

describe("parseJsonOrRaw", () => {
  it("parses valid JSON, including null and falsy values", () => {
    assert.equal(parseJsonOrRaw("null"), null);
    assert.equal(parseJsonOrRaw("false"), false);
    assert.equal(parseJsonOrRaw("0"), 0);
    assert.equal(parseJsonOrRaw('""'), "");
    assert.deepEqual(parseJsonOrRaw('{"a":[1,null]}'), { a: [1, null] });
  });

  it("returns the original text when it is not JSON", () => {
    assert.equal(parseJsonOrRaw("plain text"), "plain text");
    assert.equal(parseJsonOrRaw(""), "");
  });
});

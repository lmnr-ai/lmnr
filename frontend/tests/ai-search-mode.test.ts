import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { normalizeValue, valueFromTags } from "@/components/common/advanced-search/types";
import { buildSuggestions } from "@/components/common/advanced-search/utils";
import { paramsEqual, readParamsFromView } from "@/components/ui/infinite-datatable/views/params";

describe("AI search mode", () => {
  it("offers AI search after full-text search only where enabled", () => {
    const types = (allowAiSearch: boolean) =>
      buildSuggestions("agent leaked pii", [], new Map(), undefined, true, allowAiSearch).map((s) => s.type);
    assert.deepEqual(types(true), ["raw_search", "ai_search"]);
    assert.deepEqual(types(false), ["raw_search"]);
    // A filters-only bar has no free-text search of either kind.
    assert.deepEqual(buildSuggestions("x", [], new Map(), undefined, false, true), []);
  });

  it("keeps full-text values in their old shape and drops the mode without a query", () => {
    assert.deepEqual(valueFromTags([], " q ", "text"), { filters: [], search: "q" });
    assert.deepEqual(valueFromTags([], "q", "ai"), { filters: [], search: "q", searchMode: "ai" });
    assert.deepEqual(valueFromTags([], "  ", "ai"), { filters: [], search: "" });
    assert.deepEqual(normalizeValue({ filters: [], search: "q", searchMode: "ai" }).searchMode, "ai");
  });

  it("reads the mode from a saved view and tells the two modes apart", () => {
    const ai = readParamsFromView({ search: "q", searchMode: "ai" });
    const text = readParamsFromView({ search: "q" });
    assert.equal(ai.searchMode, "ai");
    assert.equal(text.searchMode, "text");
    assert.equal(paramsEqual(ai, text), false);
    assert.equal(readParamsFromView({ searchMode: "ai" }).searchMode, "text");
  });
});

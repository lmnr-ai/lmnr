import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { stripFormulaPrefix, toSpreadsheetCsv } from "@/lib/csv";

describe("stripFormulaPrefix", () => {
  it("removes every leading formula trigger, including ones separated by whitespace", () => {
    assert.equal(stripFormulaPrefix("=1+1"), "1+1");
    assert.equal(stripFormulaPrefix('= =HYPERLINK("x")'), 'HYPERLINK("x")');
    assert.equal(stripFormulaPrefix("- -1+1"), "1+1");
    assert.equal(stripFormulaPrefix(" +\t@SUM(A1)"), "SUM(A1)");
    assert.equal(stripFormulaPrefix("\n=1+1"), "1+1");
  });

  it("keeps numeric strings and text without a leading trigger", () => {
    assert.equal(stripFormulaPrefix("-5"), "-5");
    assert.equal(stripFormulaPrefix("+1.5"), "+1.5");
    assert.equal(stripFormulaPrefix("a=b"), "a=b");
  });
});

describe("toSpreadsheetCsv", () => {
  it("neutralizes header cells and string values, leaves numbers and objects alone", () => {
    const csv = toSpreadsheetCsv([{ "= =1+2": 1, data: "= =A1*10", target: { a: "=x" }, n: -3 }]);
    const [header, row] = csv.split("\n");
    assert.equal(header, "1+2,data,target,n");
    assert.equal(row, '1,A1*10,"{""a"":""=x""}",-3');
  });
});

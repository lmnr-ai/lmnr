import { json2csv } from "json-2-csv";

// Repeated so "= =1+1" cannot leave a formula behind after one strip; json-2-csv's
// preventCsvInjection strips a single run and never touches header cells.
const FORMULA_PREFIX = /^(?:\s*[=+\-@\t\r])+/;

export const stripFormulaPrefix = (value: string): string =>
  Number.isNaN(Number(value)) ? value.replace(FORMULA_PREFIX, "") : value;

const neutralize = (value: unknown): unknown => (typeof value === "string" ? stripFormulaPrefix(value) : value);

/** Serializes rows for spreadsheet download with formula triggers removed from keys and string values. */
export const toSpreadsheetCsv = (rows: Record<string, unknown>[]): string =>
  json2csv(
    rows.map((row) =>
      Object.fromEntries(Object.entries(row).map(([key, value]) => [stripFormulaPrefix(key), neutralize(value)]))
    ),
    {
      emptyFieldValue: "",
      expandNestedObjects: false,
    }
  );

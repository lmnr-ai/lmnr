import { Operator } from "./operators";

/** Splits a JSON filter value `key=value` on its FIRST `=`, so values may contain `=`. */
export const parseJsonFilterValue = (raw: string | number | string[]): { key: string; value: string } | null => {
  const text = String(raw);
  const idx = text.indexOf("=");
  if (idx === -1) return null;
  const key = text.slice(0, idx);
  const value = text.slice(idx + 1);
  return key && value ? { key, value } : null;
};

/**
 * ClickHouse condition for a key=value filter over a JSON string column.
 *
 * - `=` compares the string form (`"ui"` → `ui`) and the raw form (`42`, `true`).
 * - `!=` needs the key present: rows without it match neither `=` nor `!=`.
 * - `includes` matches when the key holds a list with the value; list items are compared
 *   as text, so `1` matches both `[1]` and `["1"]`.
 * - `not includes` needs the key to hold a list.
 *
 * The column goes through `ifNull` because the array functions reject a Nullable column.
 */
export const chJsonKeyValueCondition = (column: string, paramKey: string, operator: Operator): string => {
  const doc = `ifNull(${column}, '')`;
  const key = `{${paramKey}_key:String}`;
  const val = `{${paramKey}_val:String}`;
  const equals = `(simpleJSONExtractString(${doc}, ${key}) = ${val} OR simpleJSONExtractRaw(${doc}, ${key}) = ${val})`;
  const listHas = `has(JSONExtract(${doc}, ${key}, 'Array(String)'), ${val})`;

  switch (operator) {
    case Operator.Ne:
      return `(simpleJSONHas(${doc}, ${key}) AND NOT ${equals})`;
    case Operator.Includes:
      return listHas;
    case Operator.NotIncludes:
      return `(JSONType(${doc}, ${key}) = 'Array' AND NOT ${listHas})`;
    default:
      return equals;
  }
};

export const chJsonKeyValueParams = (raw: string | number | string[], paramKey: string): Record<string, string> => {
  const parsed = parseJsonFilterValue(raw);
  return parsed ? { [`${paramKey}_key`]: parsed.key, [`${paramKey}_val`]: parsed.value } : {};
};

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
 * Negates a key=value match for `!=`. A row missing the key counts as not equal: on a
 * Nullable column the match is NULL, which `ifNull` turns into false.
 */
export const applyJsonOperator = (match: string, operator: Operator): string =>
  operator === Operator.Ne ? `NOT ifNull(${match}, false)` : match;

/**
 * ClickHouse key=value match over a JSON string column. Compares the string form
 * (`"ui"` → `ui`) and the raw form (`42`, `true`), so non-string values match too.
 */
export const chJsonKeyValueCondition = (column: string, paramKey: string, operator: Operator): string =>
  applyJsonOperator(
    `(simpleJSONExtractString(${column}, {${paramKey}_key:String}) = {${paramKey}_val:String}` +
      ` OR simpleJSONExtractRaw(${column}, {${paramKey}_key:String}) = {${paramKey}_val:String})`,
    operator
  );

export const chJsonKeyValueParams = (raw: string | number | string[], paramKey: string): Record<string, string> => {
  const parsed = parseJsonFilterValue(raw);
  return parsed ? { [`${paramKey}_key`]: parsed.key, [`${paramKey}_val`]: parsed.value } : {};
};

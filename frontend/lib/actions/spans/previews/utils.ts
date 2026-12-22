import { isEmpty, isNil, isPlainObject, isString, map, mapValues, range, sumBy } from "lodash";
import Mustache from "mustache";

import { deepParseJson } from "@/lib/actions/common/utils.ts";
import { detectProvider, type ProviderHint } from "@/lib/spans/providers";

// ---------------------------------------------------------------------------
// Payload classification
// ---------------------------------------------------------------------------

const deepParseValue = (value: unknown): unknown => {
  if (!isString(value)) return value;
  try {
    const parsed = JSON.parse(value);
    return isString(parsed) ? deepParseValue(parsed) : parsed;
  } catch {
    return value;
  }
};

export type PayloadClassification =
  | { kind: "primitive"; preview: string }
  | { kind: "empty"; preview: string }
  | { kind: "object"; data: Record<string, unknown> | unknown[] }
  | { kind: "raw"; preview: string };

export const classifyPayload = (raw: unknown): PayloadClassification => {
  const parsed = deepParseValue(raw);

  if (isNil(parsed)) return { kind: "empty", preview: "" };
  if (isString(parsed)) return parsed === "" ? { kind: "empty", preview: "" } : { kind: "primitive", preview: parsed };
  if (typeof parsed === "number" || typeof parsed === "boolean") return { kind: "primitive", preview: String(parsed) };

  const deepParsed = deepParseJson(parsed);

  if (Array.isArray(deepParsed)) {
    return isEmpty(deepParsed) ? { kind: "empty", preview: "" } : { kind: "object", data: deepParsed };
  }
  if (isPlainObject(deepParsed)) {
    return isEmpty(deepParsed)
      ? { kind: "empty", preview: "" }
      : { kind: "object", data: deepParsed as Record<string, unknown> };
  }
  return { kind: "raw", preview: String(deepParsed) };
};

// ---------------------------------------------------------------------------
// Provider detection (schema-based)
// ---------------------------------------------------------------------------

export { type ProviderHint };

export const detectOutputStructure = (data: unknown): ProviderHint => detectProvider(data);

// ---------------------------------------------------------------------------
// Key classification — used by fingerprinting, decision candidates and the
// heuristic module.
// ---------------------------------------------------------------------------

export const METADATA_KEYS: ReadonlySet<string> = new Set([
  "id",
  "ids",
  "status",
  "type",
  "types",
  "kind",
  "mode",
  "version",
  "role",
  "model",
  "usage",
  "timestamp",
  "duration",
  "finish_reason",
  "token_count",
  "index",
  "logprobs",
  "created",
  "object",
  "system_fingerprint",
  "signature",
  "encrypted_content",
  "tool_use_id",
  "stop_reason",
]);

/**
 * True for machine payloads that are never a readable preview, whatever key
 * they sit under: encrypted reasoning, signatures, base64 media, `<Foo at 0x…>` reprs.
 */
export const isOpaqueString = (value: string): boolean => {
  const v = value.trim();
  if (/^<.+ at 0x[0-9a-fA-F]+>$/.test(v) || /^data:[\w.+-]+\/[\w.+-]+;base64,/.test(v)) return true;
  if (!/^[A-Za-z0-9+/=_-]{48,}$/.test(v)) return false;

  // Random base64 flips between lowercase, uppercase and digits on ~64% of chars;
  // camelCase identifiers and paths keep letters in words and stay under ~37%.
  const kinds = map(v, (c) =>
    /[a-z]/.test(c) ? "lower" : /[A-Z]/.test(c) ? "upper" : /\d/.test(c) ? "digit" : "symbol"
  );
  const flips = sumBy(range(1, kinds.length), (i) => (kinds[i] === kinds[i - 1] ? 0 : 1));
  const hasAllKinds = (["lower", "upper", "digit"] as const).every((kind) => kinds.includes(kind));
  return hasAllKinds && flips / (kinds.length - 1) >= 0.42;
};

const IDENTIFIER_KEYS: ReadonlySet<string> = new Set(["name", "action", "function", "method", "command", "tool"]);

// Keys that indicate an object is a structured response, not a flat dictionary.
const STRUCTURED_FIELD_NAMES: ReadonlySet<string> = new Set([
  ...METADATA_KEYS,
  ...IDENTIFIER_KEYS,
  "content",
  "text",
  "thinking",
  "result",
  "output",
  "message",
  "answer",
  "query",
  "description",
  "summary",
  "url",
  "path",
  "args",
  "arguments",
  "input",
  "params",
  "body",
  "data",
  "response",
  "error",
  "code",
]);

// True when an object looks like a flat key→value map (e.g. locale codes to
// translations) rather than a structured response with known fields.
const isDictionaryLike = (obj: Record<string, unknown>): boolean => {
  const keys = Object.keys(obj);
  if (keys.length < 3) return false;
  if (keys.some((k) => STRUCTURED_FIELD_NAMES.has(k))) return false;
  const firstType = typeof obj[keys[0]];
  if (firstType !== "string" && firstType !== "number" && firstType !== "boolean") return false;
  return keys.every((k) => typeof obj[k] === firstType);
};

const ARGUMENT_KEYS: ReadonlySet<string> = new Set([
  "input",
  "arguments",
  "args",
  "params",
  "parameters",
  "action_input",
  "body",
]);

/**
 * Whether an object's keys are data rather than fields. Never for the payload itself (no `parentKey`) or a tool's
 * arguments. The cache key and the decision candidates share it, so a cached field was picked for the same fields.
 */
export const isDictionary = (obj: Record<string, unknown>, parentKey?: string): boolean =>
  parentKey !== undefined && !ARGUMENT_KEYS.has(parentKey) && isDictionaryLike(obj);

// ---------------------------------------------------------------------------
// Structural fingerprinting (cache key basis)
// ---------------------------------------------------------------------------

const describeShape = (value: unknown, parentKey?: string): string => {
  if (isNil(value)) return "null";
  if (isString(value)) return "string";
  if (typeof value === "number") return "number";
  if (typeof value === "boolean") return "boolean";

  if (Array.isArray(value)) {
    if (isEmpty(value)) return "[]";
    const uniqueShapes = [...new Set(value.map((item) => describeShape(item, parentKey)))].sort();
    return uniqueShapes.length === 1 ? `[]${uniqueShapes[0]}` : `[](${uniqueShapes.join("|")})`;
  }
  if (isPlainObject(value)) {
    const obj = value as Record<string, unknown>;
    if (isDictionary(obj, parentKey)) return `{*:${describeShape(obj[Object.keys(obj)[0]])}}`;
    const entries = Object.keys(obj)
      .sort()
      .map((key) => `${key}:${describeShape(obj[key], key)}`);
    return `{${entries.join(",")}}`;
  }
  return "unknown";
};

/** Deterministic schema fingerprint for cache lookups. */
export const generateFingerprint = (spanName: string, data: unknown): string => `${spanName}:${describeShape(data)}`;

// ---------------------------------------------------------------------------
// Mustache rendering
// ---------------------------------------------------------------------------

// Attach a non-enumerable toString so Mustache renders objects/arrays as JSON
// when used as {{var}}, while sections like {{#obj}}{{field}}{{/obj}} still work.
const addStringifyToObjects = (value: unknown): unknown => {
  if (isNil(value) || isString(value) || typeof value === "number" || typeof value === "boolean") return value;

  const attach = (target: object, raw: unknown) =>
    Object.defineProperty(target, "toString", { value: () => JSON.stringify(raw), enumerable: false });

  if (Array.isArray(value)) {
    const mapped = value.map(addStringifyToObjects);
    attach(mapped, value);
    return mapped;
  }
  if (isPlainObject(value)) {
    const result = mapValues(value as Record<string, unknown>, addStringifyToObjects);
    attach(result, value);
    return result;
  }
  return value;
};

const prepareRenderTarget = (data: unknown): unknown => addStringifyToObjects(deepParseJson(data));

export const validateMustacheKey = (key: string, data: unknown): string | null => {
  try {
    const rendered = Mustache.render(key, prepareRenderTarget(data), undefined, { escape: (v) => v });
    if (!rendered) return null;
    const trimmed = rendered.trim();
    if (trimmed === "" || trimmed.toLowerCase() === "null" || rendered.includes("[object Object]")) return null;
    // Also invalidates cached templates that point at an opaque field, e.g. `{{#.}}{{{encrypted_content}}}{{/.}}`.
    if (trimmed.split(/\s+/).every(isOpaqueString)) return null;
    return rendered;
  } catch {
    return null;
  }
};

import { z } from "zod/v4";

// A signal's output fields: what the evaluator fills in for each event. Mirrors
// `app-server/src/signals/fields.rs`, limited to what a stored signal takes (no explanations).
// Only app-server compiles fields into a JSON Schema.

export const MAX_FIELDS = 20;
/** Keep in sync with `MAX_ENUM_OPTIONS` in `fields.rs` and the `26` in migrations 0143/0144. */
export const MAX_ENUM_OPTIONS = 26;
/** Score options are worth 0, 1, … in order. Keep in sync with `MAX_SCORE_OPTIONS` in `fields.rs`. */
export const MAX_SCORE_OPTIONS = 6;
export const MAX_FIELD_NAME_LEN = 64;
/**
 * Laminar writes a field's explanation and evidence next to it, under `<name>_explanation` and `<name>_evidence`,
 * so no new field name may end with either; fields stored before the rule keep their names. Keep in sync with
 * `RESERVED_SUFFIXES` in `fields.rs`.
 */
export const RESERVED_SUFFIXES = ["_explanation", "_evidence"];
/** An identifier, or a dotted path of them (`metadata.field`): migration 0143 flattened nested schemas that way. */
export const FIELD_NAME_PATTERN = /^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$/;

export const isReservedFieldName = (name: string) => RESERVED_SUFFIXES.some((suffix) => name.endsWith(suffix));
export const RESERVED_NAME_MESSAGE = `Names ending in ${RESERVED_SUFFIXES.map((s) => `"${s}"`).join(" or ")} are reserved for Laminar's explanations and evidence`;

const fieldBase = { name: z.string(), description: z.string().optional() };

export const SignalFieldSchema = z.discriminatedUnion("type", [
  z.object({ ...fieldBase, type: z.literal("string") }),
  z.object({ ...fieldBase, type: z.literal("number") }),
  z.object({
    ...fieldBase,
    type: z.literal("boolean"),
    /** What an answer means: at most one option for `true` and one for `false`. */
    options: z.array(z.object({ value: z.boolean(), description: z.string().optional() })).optional(),
  }),
  z.object({
    ...fieldBase,
    type: z.literal("enum"),
    options: z.array(z.object({ value: z.string(), description: z.string().optional() })),
  }),
  z.object({ ...fieldBase, type: z.literal("score"), options: z.array(z.object({ description: z.string() })) }),
]);

export type SignalField = z.infer<typeof SignalFieldSchema>;

const described = (description: string | undefined) => (description ? { description } : {});

/** Only the known keys, and an empty description is none, so stored and incoming fields compare equal. */
export const normalizeFields = (fields: SignalField[]): SignalField[] =>
  fields.map((field) => {
    const base = { name: field.name, ...described(field.description) };
    switch (field.type) {
      case "enum":
        return {
          ...base,
          type: "enum",
          options: field.options.map((o) => ({ value: o.value, ...described(o.description) })),
        };
      case "score":
        return { ...base, type: "score", options: field.options.map((o) => ({ description: o.description })) };
      case "boolean": {
        // Like app-server: `true` first, only the described answers, and no empty list.
        const options = (field.options ?? [])
          .filter((o) => o.description)
          .sort((a, b) => Number(b.value) - Number(a.value))
          .map((o) => ({ value: o.value, description: o.description }));
        return options.length > 0 ? { ...base, type: "boolean", options } : { ...base, type: "boolean" };
      }
      default:
        return { ...base, type: field.type };
    }
  });

/** Every problem with the fields' shape. The size limits and reserved names are separate: older signals may break them. */
export const fieldShapeProblems = (fields: SignalField[]): string[] => {
  const problems: string[] = [];
  if (fields.length === 0) problems.push("Add at least one field");
  const seen = new Set<string>();
  for (const field of fields) {
    const { name } = field;
    if (!FIELD_NAME_PATTERN.test(name)) {
      problems.push(
        `Field name "${name}" must be an identifier or a dotted path of identifiers (letters, digits and _, not starting with a digit)`
      );
    } else if (seen.has(name)) {
      problems.push(`Field "${name}" appears twice`);
    }
    seen.add(name);
    if (field.type === "enum") {
      const values = field.options.map((o) => o.value);
      if (values.length < 2) problems.push(`Field "${name}": an enum needs at least 2 options`);
      if (values.some((v) => v.trim() === "") || new Set(values).size !== values.length) {
        problems.push(`Field "${name}": enum options must be distinct and not empty`);
      }
    }
    if (field.type === "boolean" && field.options) {
      const values = field.options.map((o) => o.value);
      if (values.length > 2 || new Set(values).size !== values.length) {
        problems.push(`Field "${name}": a boolean takes at most one option for true and one for false`);
      }
    }
    if (field.type === "score") {
      if (field.options.length < 2 || field.options.length > MAX_SCORE_OPTIONS) {
        problems.push(`Field "${name}": a score needs 2 to ${MAX_SCORE_OPTIONS} options`);
      }
      if (field.options.some((o) => o.description.trim() === "")) {
        problems.push(`Field "${name}": every score option needs a description`);
      }
    }
  }
  return problems;
};

export const fieldLimitProblems = (fields: SignalField[]): string[] => {
  const problems: string[] = [];
  if (fields.length > MAX_FIELDS) problems.push(`A signal takes at most ${MAX_FIELDS} fields`);
  for (const field of fields) {
    if (field.name.length > MAX_FIELD_NAME_LEN) {
      problems.push(`Field name "${field.name}" is longer than ${MAX_FIELD_NAME_LEN} characters`);
    }
    if (field.type === "enum" && field.options.length > MAX_ENUM_OPTIONS) {
      problems.push(`Field "${field.name}": an enum takes at most ${MAX_ENUM_OPTIONS} options`);
    }
  }
  return problems;
};

/** A reserved name on each field `stored` doesn't already have. */
export const newReservedNameProblems = (fields: SignalField[], stored: SignalField[] = []): string[] => {
  const storedNames = new Set(stored.map((field) => field.name));
  return fields
    .filter(({ name }) => isReservedFieldName(name) && !storedNames.has(name))
    .map(({ name }) => `Field name "${name}": ${RESERVED_NAME_MESSAGE}`);
};

/** Normalized fields with a valid shape; callers check `fieldLimitProblems` and `newReservedNameProblems`. */
export const SignalFieldsSchema = z
  .array(SignalFieldSchema)
  .transform(normalizeFields)
  .superRefine((fields, ctx) => {
    for (const message of fieldShapeProblems(fields)) ctx.addIssue({ code: "custom", message });
  });

/** Fields on the wire (app-server's CRUD and test APIs): an object keyed by field name, in order. */
export const fieldsByName = (fields: SignalField[]): Record<string, Omit<SignalField, "name">> =>
  Object.fromEntries(fields.map(({ name, ...body }) => [name, body]));

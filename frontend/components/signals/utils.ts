import { MAX_ENUM_OPTIONS, MAX_SCORE_OPTIONS, type SignalField } from "@/lib/signals/fields";

export type SchemaFieldType = SignalField["type"];

/**
 * A boolean option (`value` `"true"` / `"false"`), an enum option (`value`), or a score option (`value` unused). The
 * description says what the answer means: optional, except on a score.
 */
export type FieldOption = { value: string; description: string };

/** One output field as the signal form edits it and the payload views render it. */
export type SchemaField = {
  name: string;
  description: string;
  type: SchemaFieldType;
  /** Boolean: `true` then `false`. Enum: its options. Score: its options, bad to good; each is worth its index. */
  options?: FieldOption[];
};

export const SCHEMA_FIELD_TYPES: { value: SchemaFieldType; label: string }[] = [
  { value: "boolean", label: "Boolean" },
  { value: "enum", label: "Enum" },
  { value: "score", label: "Score" },
  { value: "string", label: "String" },
  { value: "number", label: "Number" },
];

export const MIN_SCORE_OPTIONS = 2;
const DEFAULT_SCORE_OPTION_COUNT = 3;

/** The most options a field of `type` takes. A boolean has its two, so it has no adder. */
export const maxOptions = (type: SchemaFieldType) =>
  type === "boolean" ? 2 : type === "score" ? MAX_SCORE_OPTIONS : MAX_ENUM_OPTIONS;

/** A field whose answer is one of its options. */
export const hasOptions = (field: Pick<SchemaField, "type">) =>
  field.type === "boolean" || field.type === "enum" || field.type === "score";

const BOOLEAN_VALUES = ["true", "false"] as const;

export const newOption = (type: SchemaFieldType, value = "", description = ""): FieldOption => ({
  value: type === "score" ? "" : value,
  description,
});

/** The options a new field of `type` starts with. */
export const defaultOptions = (type: SchemaFieldType): FieldOption[] | undefined => {
  if (type === "boolean") return BOOLEAN_VALUES.map((value) => newOption(type, value));
  if (type === "enum") return [];
  if (type === "score") return Array.from({ length: DEFAULT_SCORE_OPTION_COUNT }, () => newOption(type));
  return undefined;
};

export const newSchemaField = (type: SchemaFieldType): SchemaField => ({
  name: "",
  description: "",
  type,
  options: defaultOptions(type),
});

export const getDefaultSchemaFields = (): SchemaField[] => [newSchemaField("string")];

/** The labels of a field's options in display order: a boolean's or an enum's values, a score's 0, 1, … */
export const optionLabels = (field: Pick<SchemaField, "type" | "options">): string[] =>
  (field.options ?? []).map((o, i) => (field.type === "score" ? String(i) : o.value));

/** What keeps a row's options from saving, the same rules `fieldShapeProblems` applies on save. */
export const optionsProblem = (field: Pick<SchemaField, "type" | "options">): string | undefined => {
  const options = field.options ?? [];
  if (field.type === "enum") {
    const values = options.map((o) => o.value.trim()).filter(Boolean);
    if (values.length < 2) return "An enum needs at least 2 options";
    if (new Set(values).size !== values.length) return "Enum options must be distinct";
  }
  if (field.type === "score" && options.some((o) => !o.description.trim())) {
    return "Every score level needs a description";
  }
  return undefined;
};

/**
 * The form rows as stored fields. Rows without a name, enum options without a value and boolean options without a
 * description are dropped, so a plain boolean stays `{ type: "boolean" }`.
 */
export const schemaFieldsToSignalFields = (rows: SchemaField[]): SignalField[] =>
  rows
    .filter((row) => row.name.trim())
    .map((row) => {
      const base = { name: row.name, ...(row.description ? { description: row.description } : {}) };
      const options = row.options ?? [];
      switch (row.type) {
        case "enum":
          return {
            ...base,
            type: "enum",
            options: options
              .filter((o) => o.value.trim())
              .map((o) => ({ value: o.value.trim(), ...(o.description ? { description: o.description } : {}) })),
          };
        case "score":
          return { ...base, type: "score", options: options.map((o) => ({ description: o.description })) };
        case "boolean": {
          const described = options
            .filter((o) => o.description)
            .map((o) => ({ value: o.value === "true", description: o.description }));
          return described.length > 0 ? { ...base, type: "boolean", options: described } : { ...base, type: "boolean" };
        }
        default:
          return { ...base, type: row.type };
      }
    });

export const signalFieldsToSchemaFields = (fields: SignalField[]): SchemaField[] =>
  fields.length > 0
    ? fields.map((field) => ({
        name: field.name,
        description: field.description ?? "",
        type: field.type,
        ...(field.type === "enum"
          ? { options: field.options.map((o) => newOption("enum", o.value, o.description ?? "")) }
          : {}),
        ...(field.type === "score" ? { options: field.options.map((o) => newOption("score", "", o.description)) } : {}),
        ...(field.type === "boolean"
          ? {
              options: BOOLEAN_VALUES.map((value) =>
                newOption("boolean", value, field.options?.find((o) => String(o.value) === value)?.description ?? "")
              ),
            }
          : {}),
      }))
    : getDefaultSchemaFields();

import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, before, describe, it } from "node:test";

import { PGlite } from "@electric-sql/pglite";

import { buildChangelog } from "@/components/signal/versions-section/changelog";
import {
  newSchemaField,
  optionsProblem,
  schemaFieldsToSignalFields,
  signalFieldsToSchemaFields,
} from "@/components/signals/utils";
import { comparable, type SignalDefinition } from "@/lib/actions/signal-versions/definition";
import {
  fieldLimitProblems,
  fieldsByName,
  MAX_FIELDS,
  MAX_SCORE_OPTIONS,
  newReservedNameProblems,
  type SignalField,
  SignalFieldsSchema,
} from "@/lib/signals/fields";

const read = (path: string) => readFileSync(join(__dirname, path), "utf8");
const MIGRATIONS = [
  "0143_signal_fields.sql",
  "0144_signal_fields_not_null.sql",
  "0145_drop_signal_structured_output_schema.sql",
].map((name) => read(`../lib/db/migrations/${name}`));
const BREAKPOINT = "--> statement-breakpoint";

const score = (...descriptions: string[]) => descriptions.map((description) => ({ description }));

describe("signal fields", () => {
  it("are normalized and checked for shape, with the limits separate", () => {
    const parsed = SignalFieldsSchema.parse([
      { name: "metadata.reason", type: "string", description: "", extra: 1 },
      {
        name: "level",
        type: "enum",
        options: [
          { value: "low", description: "" },
          { value: "high", description: "bad" },
        ],
      },
      { name: "quality", type: "score", options: [{ description: "bad", explain: true }, { description: "good" }] },
      {
        name: "ok",
        type: "boolean",
        options: [
          { value: true, description: "" },
          { value: false, description: "failed" },
        ],
      },
      { name: "plain", type: "boolean", options: [] },
      {
        name: "flipped",
        type: "boolean",
        options: [
          { value: false, description: "F" },
          { value: true, description: "T" },
        ],
      },
    ]);
    assert.deepStrictEqual(parsed, [
      { name: "metadata.reason", type: "string" },
      { name: "level", type: "enum", options: [{ value: "low" }, { value: "high", description: "bad" }] },
      { name: "quality", type: "score", options: score("bad", "good") },
      { name: "ok", type: "boolean", options: [{ value: false, description: "failed" }] },
      { name: "plain", type: "boolean" },
      {
        name: "flipped",
        type: "boolean",
        options: [
          { value: true, description: "T" },
          { value: false, description: "F" },
        ],
      },
    ]);
    // Stored booleans are in the form's order, so loading and saving one changes nothing.
    for (const field of parsed) {
      assert.deepStrictEqual(schemaFieldsToSignalFields(signalFieldsToSchemaFields([field])), [field]);
    }

    for (const bad of [
      [],
      [{ name: "1st", type: "string" }],
      [
        { name: "a", type: "string" },
        { name: "a", type: "number" },
      ],
      [{ name: "k", type: "enum", options: [{ value: "x" }] }],
      [
        {
          name: "b",
          type: "boolean",
          options: [
            { value: true, description: "a" },
            { value: true, description: "b" },
          ],
        },
      ],
      [{ name: "q", type: "score", options: score("only") }],
      [{ name: "q", type: "score", options: score("bad", " ") }],
      [
        {
          name: "q",
          type: "score",
          options: score(...Array.from({ length: MAX_SCORE_OPTIONS + 1 }, (_, i) => `s${i}`)),
        },
      ],
    ]) {
      assert.equal(SignalFieldsSchema.safeParse(bad).success, false, JSON.stringify(bad));
    }

    // Only Laminar's `_explanation` and `_evidence` suffixes are reserved, not the words.
    const natural = [
      { name: "explanation", type: "string" as const },
      { name: "refund.explanation", type: "string" as const },
      { name: "evidence_count", type: "number" as const },
      { name: "_lmnr_note", type: "string" as const },
    ];
    assert.equal(SignalFieldsSchema.safeParse(natural).success, true);
    assert.deepStrictEqual(newReservedNameProblems(natural), []);

    // Reserved names are a valid shape, and only a field the signal doesn't have yet can't take one.
    const reserved = ["ok_explanation", "x.ok_evidence", "_explanation"].map((name) => ({
      name,
      type: "string" as const,
    }));
    assert.equal(SignalFieldsSchema.safeParse(reserved).success, true);
    assert.equal(newReservedNameProblems(reserved).length, 3);
    const stored: SignalField[] = [{ name: "ok", type: "boolean" }, reserved[0]];
    const edited: SignalField[] = [...stored, { name: "kind_evidence", type: "string" }];
    assert.equal(newReservedNameProblems(stored, stored).length, 0);
    assert.deepStrictEqual(
      newReservedNameProblems(edited, stored).map((p) => p.split(":")[0]),
      ['Field name "kind_evidence"']
    );

    const many = Array.from({ length: MAX_FIELDS + 1 }, (_, i) => ({ name: `f${i}`, type: "string" as const }));
    assert.equal(SignalFieldsSchema.safeParse(many).success, true);
    assert.equal(fieldLimitProblems(many).length, 1);
  });

  it("round-trip through the signal form", () => {
    const fields: SignalField[] = [
      { name: "reason", type: "string", description: "why" },
      { name: "level", type: "enum", options: [{ value: "low", description: "cosmetic" }, { value: "high" }] },
      { name: "meta.ok", type: "boolean" },
      { name: "done", type: "boolean", options: [{ value: false, description: "a step failed" }] },
      { name: "quality", type: "score", description: "How good", options: score("bad", "fine", "good") },
    ];
    assert.deepStrictEqual(schemaFieldsToSignalFields(signalFieldsToSchemaFields(fields)), fields);
    // Both answers get a row; a row left blank saves nothing, so a plain boolean stays plain.
    assert.deepStrictEqual(signalFieldsToSchemaFields([fields[3]])[0].options, [
      { value: "true", description: "" },
      { value: "false", description: "a step failed" },
    ]);
    assert.deepStrictEqual(schemaFieldsToSignalFields([{ ...newSchemaField("boolean"), name: "b" }]), [
      { name: "b", type: "boolean" },
    ]);
    assert.deepStrictEqual(
      schemaFieldsToSignalFields([
        { name: "", description: "", type: "string" },
        {
          name: "kind",
          description: "",
          type: "enum",
          options: [
            { value: " a ", description: "" },
            { value: " ", description: "cleared" },
          ],
        },
      ]),
      [{ name: "kind", type: "enum", options: [{ value: "a" }] }]
    );
  });

  it("keep the form invalid until their options would save", () => {
    const opt = (value: string, description = "") => ({ value, description });
    const saveable = (field: Parameters<typeof optionsProblem>[0]) => {
      const problem = optionsProblem(field);
      const [stored] = schemaFieldsToSignalFields([{ name: "f", description: "", ...field }]);
      assert.equal(problem === undefined, SignalFieldsSchema.safeParse([stored]).success, JSON.stringify(field));
      return problem === undefined;
    };
    assert.equal(saveable({ type: "enum", options: [] }), false);
    assert.equal(saveable({ type: "enum", options: [opt("a"), opt(" ")] }), false);
    assert.equal(saveable({ type: "enum", options: [opt("a"), opt("a ")] }), false);
    assert.equal(saveable({ type: "enum", options: [opt("a"), opt(" "), opt("b")] }), true);
    assert.equal(saveable({ type: "score", options: [opt("", "bad"), opt("", " ")] }), false);
    assert.equal(saveable({ type: "score", options: [opt("", "bad"), opt("", "good")] }), true);
    assert.equal(saveable({ type: "string" }), true);
    assert.equal(saveable({ type: "boolean", options: [opt("true", "yes"), opt("false")] }), true);
  });

  it("travel keyed by name, in order", () => {
    const fields: SignalField[] = [
      { name: "quality", type: "score", options: score("bad", "good") },
      { name: "meta.ok", type: "boolean", description: "Did it pass" },
    ];
    const wire = fieldsByName(fields);
    assert.deepStrictEqual(Object.keys(wire), ["quality", "meta.ok"]);
    assert.deepStrictEqual(wire["meta.ok"], { type: "boolean", description: "Did it pass" });
  });

  it("alone decide snapshot changes", () => {
    const definition = (fields: SignalField[], extra: Record<string, unknown> = {}) =>
      ({ name: "s", prompt: "p", fields, trigger: [], filters: [], ...extra }) as unknown as SignalDefinition;
    const field: SignalField = { name: "a", type: "string" };
    // Older snapshots also hold the schema compiled from their fields.
    assert.deepStrictEqual(
      comparable(definition([field], { structuredOutputSchema: { type: "object", required: ["a"] } })),
      comparable(definition([field]))
    );
    assert.notDeepStrictEqual(
      comparable(definition([field, { name: "b", type: "number" }])),
      comparable(definition([{ name: "b", type: "number" }, field]))
    );
    assert.notDeepStrictEqual(
      comparable(definition([{ name: "q", type: "score", options: score("bad", "good") }])),
      comparable(definition([{ name: "q", type: "score", options: score("bad", "great") }]))
    );
  });

  it("show in the versions changelog", () => {
    const definition = (fields: SignalField[], extra: Record<string, unknown> = {}) => ({
      name: "s",
      prompt: "p",
      fields,
      trigger: [],
      filters: [],
      ...extra,
    });
    const before = definition([{ name: "a", type: "string" }], { structuredOutputSchema: { type: "object" } });
    const after = definition([
      { name: "a", type: "string" },
      { name: "q", type: "score", options: score("bad", "good") },
    ]);
    const [newest, oldest] = buildChangelog([
      { version: 1, createdAt: "2026-12-01", definition: before },
      { version: 2, createdAt: "2026-12-02", definition: after },
    ]);
    assert.ok(oldest.fields.some((f) => f.label === "Fields"));
    assert.equal(newest.summary, "Fields changed");
    assert.deepStrictEqual(JSON.parse(newest.fields[0].after), after.fields);
  });
});

describe("signal fields migrations", () => {
  it("carry the same converter functions", () => {
    const [first, second] = MIGRATIONS.map((migration) =>
      migration
        .split(BREAKPOINT)
        .filter((statement) => statement.includes("CREATE OR REPLACE FUNCTION pg_temp."))
        .map((statement) => statement.slice(statement.indexOf("CREATE OR REPLACE FUNCTION")))
    );
    assert.equal(first.length, 4);
    assert.deepStrictEqual(second, first, "0144's converter drifted from 0143's");
  });

  let client: PGlite;
  const projectId = randomUUID();
  const ids: Record<string, string> = {};

  const signal = async (name: string) => {
    const result = await client.query<{ version: number; fields: unknown; schema: unknown }>(
      "SELECT version, fields, structured_output_schema AS schema FROM signals WHERE id = $1",
      [ids[name]]
    );
    return result.rows[0];
  };
  const snapshots = async (name: string) =>
    (
      await client.query<{ version: number; definition: Record<string, unknown> }>(
        "SELECT version, definition FROM signal_versions WHERE signal_id = $1 ORDER BY version",
        [ids[name]]
      )
    ).rows;
  const insertSignal = async (name: string, schema: unknown, version = 1) => {
    ids[name] = randomUUID();
    await client.query(
      "INSERT INTO signals (id, project_id, name, structured_output_schema, version) VALUES ($1, $2, $3, $4, $5)",
      [ids[name], projectId, name, JSON.stringify(schema), version]
    );
    for (let v = 1; v <= version; v++) {
      await client.query(
        "INSERT INTO signal_versions (project_id, signal_id, version, definition) VALUES ($1, $2, $3, $4)",
        [projectId, ids[name], v, JSON.stringify({ name, prompt: "p", structuredOutputSchema: schema, notes: [] })]
      );
    }
  };
  const exec = (sql: string) => client.exec(sql.replaceAll(BREAKPOINT, ""));

  before(async () => {
    client = new PGlite();
    await client.exec(`
      CREATE TABLE signals (
        id uuid PRIMARY KEY, project_id uuid NOT NULL, name text NOT NULL, prompt text NOT NULL DEFAULT 'p',
        structured_output_schema jsonb NOT NULL, metadata jsonb NOT NULL DEFAULT '{}', version integer NOT NULL DEFAULT 1
      );
      CREATE TABLE signal_versions (
        project_id uuid NOT NULL, signal_id uuid NOT NULL, version integer NOT NULL, definition jsonb NOT NULL,
        PRIMARY KEY (signal_id, version)
      );
    `);
    await insertSignal("exact", {
      type: "object",
      required: ["level", "reason"],
      properties: { reason: { type: "string", description: "" }, level: { type: "string", enum: ["low", "high"] } },
    });
    await insertSignal(
      "nested",
      {
        type: "object",
        required: ["meta"],
        properties: { meta: { type: "object", properties: { ok: { type: "boolean" } } } },
      },
      2
    );
    await exec(MIGRATIONS[0]);
    // What the previous build writes between 0143 and 0144 on Cloud: no fields, so the default.
    await insertSignal("between", { type: "object", required: ["n"], properties: { n: { type: "number" } } });
    await insertSignal("betweenLossy", { type: "object", properties: { n: { type: "integer" } } });
    await exec(MIGRATIONS[1]);
  });
  const schemaOf = (name: string, type: string) => ({
    type: "object",
    properties: { [name]: { type } },
    required: [name],
  });
  after(() => client.close());

  it("pass the converter fixtures", async () => {
    // The migrations' functions live in this session's `pg_temp`.
    await client.exec(read("signal-fields-cases.sql"));
  });

  it("convert an exact signal in place", async () => {
    const row = await signal("exact");
    assert.equal(row.version, 1);
    assert.deepStrictEqual(row.fields, [
      { name: "level", type: "enum", options: [{ value: "low" }, { value: "high" }] },
      { name: "reason", type: "string" },
    ]);
    const versions = await snapshots("exact");
    assert.equal(versions.length, 1);
    assert.deepStrictEqual(versions[0].definition.fields, row.fields);
  });

  it("move a lossy signal onto its fields as a new version", async () => {
    const row = await signal("nested");
    const fields = [{ name: "meta.ok", type: "boolean" }];
    assert.equal(row.version, 3);
    assert.deepStrictEqual(row.fields, fields);
    assert.deepStrictEqual(row.schema, schemaOf("meta.ok", "boolean"));
    const versions = await snapshots("nested");
    assert.deepStrictEqual(
      versions.map((v) => v.version),
      [1, 2, 3]
    );
    assert.deepStrictEqual(versions[0].definition.fields, fields);
    assert.deepStrictEqual(versions[2].definition.fields, fields);
    assert.deepStrictEqual(versions[2].definition.structuredOutputSchema, row.schema);
    assert.deepStrictEqual(versions[2].definition.notes, []);
  });

  it("convert rows written between the two, then drop the default", async () => {
    assert.deepStrictEqual((await signal("between")).fields, [{ name: "n", type: "number" }]);
    assert.ok((await snapshots("between"))[0].definition.fields);
    assert.equal((await signal("exact")).version, 1, "0144 leaves rows 0143 converted alone");
    assert.equal((await signal("nested")).version, 3);

    const lossy = await signal("betweenLossy");
    const fields = [{ name: "n", type: "number" }];
    assert.equal(lossy.version, 2);
    assert.deepStrictEqual(lossy.fields, fields);
    assert.deepStrictEqual(lossy.schema, schemaOf("n", "number"));
    const versions = await snapshots("betweenLossy");
    assert.deepStrictEqual(
      versions.map((v) => [v.version, v.definition.fields, v.definition.structuredOutputSchema]),
      [
        [1, fields, { type: "object", properties: { n: { type: "integer" } } }],
        [2, fields, lossy.schema],
      ]
    );
    const column = await client.query<{ is_nullable: string; column_default: string | null }>(
      "SELECT is_nullable, column_default FROM information_schema.columns WHERE table_name = 'signals' AND column_name = 'fields'"
    );
    assert.deepStrictEqual(column.rows[0], { is_nullable: "NO", column_default: null });
  });

  it("drop the schema column, leaving every snapshot its fields (0145)", async () => {
    await exec(MIGRATIONS[2]);
    const columns = await client.query<{ column_name: string }>(
      "SELECT column_name FROM information_schema.columns WHERE table_name = 'signals'"
    );
    assert.ok(!columns.rows.some((c) => c.column_name === "structured_output_schema"));
    for (const name of Object.keys(ids)) {
      for (const { definition } of await snapshots(name)) {
        assert.ok(Array.isArray(definition.fields) && definition.fields.length > 0, name);
      }
    }
  });
});

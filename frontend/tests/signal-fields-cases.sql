-- Converter fixtures for migrations 0143/0144. `tests/signal-fields.test.ts` runs this in the
-- session that applied them, since their functions live in `pg_temp`. Raises with the list of
-- mismatching cases.

-- The stored schema without what `fields` leaves out at no loss: empty-string descriptions (the UI
-- writes them for fields left blank) and a top-level `additionalProperties: false`.
CREATE OR REPLACE FUNCTION pg_temp.signal_fields_comparable_schema(schema jsonb) RETURNS jsonb
LANGUAGE sql IMMUTABLE AS $$
  SELECT jsonb_set(
    CASE WHEN schema -> 'additionalProperties' = 'false' THEN schema - 'additionalProperties' ELSE schema END,
    '{properties}',
    coalesce((
      SELECT jsonb_object_agg(k, CASE WHEN v ->> 'description' = '' THEN v - 'description' ELSE v END)
      FROM jsonb_each(schema -> 'properties') AS e(k, v)
    ), '{}')
  )
$$;

CREATE TEMP TABLE signal_fields_cases (label text, schema jsonb, expected jsonb);
INSERT INTO signal_fields_cases VALUES
(
  'UI form: blank description, enum, required in the order written',
  '{"type": "object", "required": ["severity", "description"], "properties": {
    "description": {"type": "string", "description": ""},
    "severity": {"type": "string", "enum": ["low", "high"], "description": "How bad"}}}',
  '{"fields": [
    {"name": "severity", "type": "enum", "description": "How bad", "options": [{"value": "low"}, {"value": "high"}]},
    {"name": "description", "type": "string"}],
   "losses": [], "overLimits": []}'
),
(
  'number and boolean',
  '{"type": "object", "required": ["score", "passed"], "properties": {
    "score": {"type": "number", "description": "0 to 10"}, "passed": {"type": "boolean"}}}',
  '{"fields": [{"name": "score", "type": "number", "description": "0 to 10"}, {"name": "passed", "type": "boolean"}],
   "losses": [], "overLimits": []}'
),
(
  'nested object, array of enum, integer, renamed segment, optional child',
  '{"type": "object", "required": ["metadata"], "properties": {"metadata": {
    "type": "object", "description": "Extra", "required": ["tags"], "properties": {
      "user id": {"type": "integer"},
      "tags": {"type": "array", "items": {"type": "string", "enum": ["a", "b"]}}}}}}',
  '{"fields": [
    {"name": "metadata.tags", "type": "string", "description": "(list; each one of: a, b)"},
    {"name": "metadata.user_id", "type": "number"}],
   "losses": ["flattened:metadata", "object_description:metadata", "array:metadata.tags",
     "optional:metadata.user id", "renamed:metadata.user id->metadata.user_id", "integer:metadata.user id"],
   "overLimits": []}'
),
(
  'nullable, composite, inferred enum type, non-object property, dropped keyword, nested explanation',
  '{"type": "object", "title": "X", "required": ["a", "zzz"], "properties": {
    "a": {"type": ["string", "null"], "enum": ["only"]},
    "b": {"anyOf": [{"type": "string"}]},
    "c": {"enum": [1, 2, 3]},
    "d": true,
    "e": {"type": "string", "maxLength": 5},
    "e_": {"type": "object"},
    "x": {"type": "object", "properties": {"explanation": {"type": "string"}}}}}',
  '{"fields": [
    {"name": "a", "type": "string", "description": "One of: only."},
    {"name": "b", "type": "string"},
    {"name": "c", "type": "number", "description": "One of: 1, 2, 3."},
    {"name": "d", "type": "string"},
    {"name": "e", "type": "string"},
    {"name": "x.explanation", "type": "string"},
    {"name": "e_", "type": "string"}],
   "losses": ["top_level_keyword:title", "required_unknown:zzz",
     "nullable:a", "enum_coerced:a",
     "optional:b", "composite:b",
     "optional:c", "type_inferred:c", "enum_coerced:c",
     "optional:d", "untyped:d",
     "optional:e", "keyword:e:maxLength",
     "optional:x", "flattened:x", "optional:x.explanation",
     "optional:e_", "free_form_object:e_"],
   "overLimits": []}'
),
(
  'Laminar''s reserved suffixes, as is, after a rename and nested',
  '{"type": "object", "required": ["ok", "ok_explanation", "ok_explanation_2", "step evidence", "explanation", "m"],
   "properties": {
    "ok": {"type": "boolean"}, "ok_explanation": {"type": "string"}, "ok_explanation_2": {"type": "string"},
    "step evidence": {"type": "string"}, "explanation": {"type": "string"},
    "m": {"type": "object", "required": ["x_evidence"], "properties": {"x_evidence": {"type": "string"}}}}}',
  '{"fields": [{"name": "ok", "type": "boolean"}, {"name": "ok_explanation_3", "type": "string"},
    {"name": "ok_explanation_2", "type": "string"}, {"name": "step_evidence_2", "type": "string"},
    {"name": "explanation", "type": "string"}, {"name": "m.x_evidence_2", "type": "string"}],
   "losses": ["renamed:ok_explanation->ok_explanation_3", "renamed:step evidence->step_evidence",
     "renamed:step_evidence->step_evidence_2", "flattened:m", "renamed:m.x_evidence->m.x_evidence_2"],
   "overLimits": []}'
),
(
  'renamed field collides with a valid name, which keeps it',
  '{"type": "object", "required": ["a-b", "a_b"], "properties": {"a-b": {"type": "string"}, "a_b": {"type": "string"}}}',
  '{"fields": [{"name": "a_b_2", "type": "string"}, {"name": "a_b", "type": "string"}],
   "losses": ["renamed:a-b->a_b", "renamed:a_b->a_b_2"], "overLimits": []}'
),
(
  'enums that are not 2 to 26 distinct non-empty strings',
  '{"type": "object", "required": ["one", "dup", "blank", "many", "flag"], "properties": {
    "one": {"type": "string", "enum": ["x"]},
    "dup": {"type": "string", "enum": ["x", "x"]},
    "blank": {"type": "string", "enum": ["x", " "]},
    "many": {"type": "string", "enum": ["v1","v2","v3","v4","v5","v6","v7","v8","v9","v10","v11","v12","v13","v14","v15","v16","v17","v18","v19","v20","v21","v22","v23","v24","v25","v26","v27"]},
    "flag": {"type": "boolean", "enum": [true]}}}',
  '{"fields": [
    {"name": "one", "type": "string", "description": "One of: x."},
    {"name": "dup", "type": "string", "description": "One of: x, x."},
    {"name": "blank", "type": "string", "description": "One of: x,  ."},
    {"name": "many", "type": "string", "description": "One of: v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15, v16, v17, v18, v19, v20, v21, v22, v23, v24, v25, v26, v27."},
    {"name": "flag", "type": "boolean", "description": "One of: true."}],
   "losses": ["enum_coerced:one", "enum_coerced:dup", "enum_coerced:blank", "enum_coerced:many", "enum_coerced:flag"],
   "overLimits": []}'
),
(
  'no required list, unknown type, top-level extras',
  '{"type": "object", "additionalProperties": true, "properties": {"when": {"type": "date"}}}',
  '{"fields": [{"name": "when", "type": "string"}],
   "losses": ["top_level_keyword:additionalProperties", "optional:when", "unknown_type:when:date"],
   "overLimits": []}'
),
(
  'additionalProperties false is no loss, at the top and on a flattened object',
  '{"type": "object", "additionalProperties": false, "required": ["r"], "properties": {
    "r": {"type": "object", "additionalProperties": false, "required": ["ok"], "properties": {"ok": {"type": "boolean"}}}}}',
  '{"fields": [{"name": "r.ok", "type": "boolean"}], "losses": ["flattened:r"], "overLimits": []}'
),
(
  'dotted keys stay paths; a literal dotted key and a flattened one with the same path',
  '{"type": "object", "required": ["a.b", "a", "x y.z"], "properties": {
    "a.b": {"type": "string"},
    "a": {"type": "object", "required": ["b"], "properties": {"b": {"type": "number"}}},
    "x y.z": {"type": "string"}}}',
  '{"fields": [
    {"name": "a.b", "type": "string"},
    {"name": "a.b_2", "type": "number"},
    {"name": "x_y.z", "type": "string"}],
   "losses": ["flattened:a", "renamed:a.b->a.b_2", "renamed:x y.z->x_y.z"], "overLimits": []}'
),
(
  'no properties',
  '{"type": "object", "properties": {}}',
  '{"fields": [{"name": "description", "type": "string"}], "losses": ["no_properties"], "overLimits": []}'
),
(
  'not an object',
  '"free text"',
  '{"fields": [{"name": "description", "type": "string"}], "losses": ["no_properties"], "overLimits": []}'
),
(
  'over the API limits',
  (SELECT jsonb_build_object(
    'type', 'object',
    'properties', jsonb_object_agg('f' || i, '{"type": "string"}'::jsonb)
      || jsonb_build_object(repeat('n', 65), '{"type": "string"}'::jsonb),
    'required', jsonb_agg('f' || i) || to_jsonb(ARRAY[repeat('n', 65)])
  ) FROM generate_series(1, 20) AS i),
  NULL
);

DO $$
DECLARE
  c record;
  got jsonb;
  again jsonb;
  failures text[] := '{}';
BEGIN
  FOR c IN SELECT * FROM signal_fields_cases LOOP
    got := pg_temp.signal_fields_from_schema(c.schema);
    IF c.expected IS NULL THEN
      IF got -> 'overLimits' <> to_jsonb(ARRAY['name_too_long:' || repeat('n', 65), 'too_many_fields:21'])
        OR jsonb_array_length(got -> 'losses') <> 0
      THEN
        failures := failures || (c.label || E'\n  got: ' || got::text);
      END IF;
    ELSIF got <> c.expected THEN
      failures := failures || (c.label || E'\n  got:      ' || got::text || E'\n  expected: ' || c.expected::text);
    END IF;
    IF jsonb_array_length(got -> 'losses') = 0
      AND pg_temp.signal_fields_to_schema(got -> 'fields') <> pg_temp.signal_fields_comparable_schema(c.schema)
    THEN
      failures := failures || (c.label || ': exact, but compiles back to '
        || pg_temp.signal_fields_to_schema(got -> 'fields')::text);
    END IF;
    -- Migration 0144 re-converts any row whose fields differ from its schema's conversion, so a
    -- schema compiled from fields must convert back to exactly those fields.
    again := pg_temp.signal_fields_from_schema(pg_temp.signal_fields_to_schema(got -> 'fields'));
    IF again -> 'fields' <> got -> 'fields' OR jsonb_array_length(again -> 'losses') <> 0 THEN
      failures := failures || (c.label || ': not idempotent, the compiled schema converts to '
        || again::text);
    END IF;
  END LOOP;
  IF cardinality(failures) > 0 THEN
    RAISE EXCEPTION E'% case(s) fail:\n%', cardinality(failures), array_to_string(failures, E'\n');
  END IF;
  RAISE NOTICE 'all % cases pass', (SELECT count(*) FROM signal_fields_cases);
END
$$;

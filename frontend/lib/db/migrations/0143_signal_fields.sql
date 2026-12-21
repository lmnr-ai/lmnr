-- LAM-2733: signals get `fields`, the typed output list the Signals API takes, converted from
-- each stored output JSON Schema (`signals.structured_output_schema`) by the functions below.
-- Every schema converts; whatever the fields can't say is a loss. A signal that converts with
-- a loss runs on its converted fields from now on: its schema is rewritten from them and that
-- is recorded as a new version.
--
-- Laminar Cloud applies migrations by hand, in three steps:
--   psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 --single-transaction -f 0143_signal_fields.sql
--   deploy this release
--   psql "$DATABASE_URL" -X -v ON_ERROR_STOP=1 --single-transaction -f 0144_signal_fields_not_null.sql
-- psql reads the drizzle breakpoint lines as comments. 0144 converts the rows the previous
-- build wrote in between, then drops the column default.
--
-- The functions live in `pg_temp`, so they exist only for the session that runs this file;
-- 0144 carries the same ones (`tests/signal-fields.test.ts` checks it). Conversion rules:
--   nested object `a: {properties: {b}}`    -> field `a.b` (flattened recursively)
--   free-form object (no properties)        -> string
--   array                                   -> string, description + "(list)"
--   integer                                 -> number
--   ["T", "null"]                           -> T
--   several non-null types, anyOf/oneOf/$ref, no type -> string
--   string enum of 2..26 distinct non-empty strings   -> enum
--   any other enum                          -> its base type, description + "One of: ..."
--   field missing from `required`           -> required
--   a name segment that is not an identifier -> invalid characters replaced with `_`
--   a name ending in `_explanation` or `_evidence` -> a `_2` suffix (Laminar's keys)
--   schema without properties               -> one `description` string field
-- `additionalProperties: false` is dropped without a loss: the evaluator already rejects keys
-- outside the fields. A key that is already a dotted path (`a.b`, as `fields` compile to) stays
-- one, so converting a schema compiled from fields gives back the same fields.
-- More than 20 fields and names over 64 characters are reported in `overLimits` and kept.

-- A property key as a dotted path of identifiers: each `.`-separated segment matches
-- `^[A-Za-z_][A-Za-z0-9_]*$`.
CREATE OR REPLACE FUNCTION pg_temp.signal_fields_path(key text) RETURNS text
LANGUAGE sql IMMUTABLE AS $$
  SELECT coalesce(string_agg(
    CASE
      WHEN seg ~ '^[A-Za-z_][A-Za-z0-9_]*$' THEN seg
      ELSE regexp_replace(CASE WHEN seg ~ '^[A-Za-z_]' THEN seg ELSE '_' || seg END, '[^A-Za-z0-9_]', '_', 'g')
    END,
    '.' ORDER BY ord
  ), '_')
  FROM unnest(string_to_array(key, '.')) WITH ORDINALITY AS t(seg, ord)
$$;
--> statement-breakpoint

-- One row per field under `props`, in `required` order, then jsonb key order, with the field's
-- original dotted path. A row with a NULL field carries the losses of an object that was
-- flattened into its children.
CREATE OR REPLACE FUNCTION pg_temp.signal_fields_walk(props jsonb, req jsonb, src_prefix text, dst_prefix text)
RETURNS TABLE (out_field jsonb, out_losses text[], out_src text)
LANGUAGE plpgsql AS $$
DECLARE
  entry record;
  src text;
  dst text;
  prop jsonb;
  ty text;
  type_names text[];
  vals jsonb;
  descr text;
  hints text[];
  l text[];
  allowed text[];
  options jsonb;
  extra text[];
  composite boolean;
BEGIN
  FOR entry IN
    SELECT e.key, e.value
    FROM jsonb_each(props) WITH ORDINALITY AS e(key, value, ord)
    LEFT JOIN LATERAL (
      SELECT min(r.ord) AS ord
      FROM jsonb_array_elements_text(CASE WHEN jsonb_typeof(req) = 'array' THEN req ELSE '[]' END)
        WITH ORDINALITY AS r(v, ord)
      WHERE r.v = e.key
    ) r ON true
    ORDER BY r.ord NULLS LAST, e.ord
  LOOP
    l := '{}';
    hints := '{}';
    options := NULL;
    descr := NULL;
    composite := false;
    src := src_prefix || entry.key;
    dst := dst_prefix || pg_temp.signal_fields_path(entry.key);
    prop := entry.value;
    out_src := src;

    IF jsonb_typeof(req) IS DISTINCT FROM 'array' OR NOT req @> to_jsonb(entry.key) THEN
      l := l || ('optional:' || src);
    END IF;
    IF dst <> dst_prefix || entry.key THEN
      l := l || ('renamed:' || src || '->' || dst);
    END IF;

    IF jsonb_typeof(prop) IS DISTINCT FROM 'object' THEN
      l := l || ('untyped:' || src);
      out_field := jsonb_build_object('name', dst, 'type', 'string');
      out_losses := l;
      RETURN NEXT;
      CONTINUE;
    END IF;

    CASE jsonb_typeof(prop -> 'type')
      WHEN 'string' THEN
        ty := prop ->> 'type';
      WHEN 'array' THEN
        SELECT array_agg(x ORDER BY o) INTO type_names
        FROM jsonb_array_elements_text(prop -> 'type') WITH ORDINALITY AS t(x, o)
        WHERE x <> 'null';
        IF prop -> 'type' ? 'null' THEN
          l := l || ('nullable:' || src);
        END IF;
        IF coalesce(cardinality(type_names), 0) = 1 THEN
          ty := type_names[1];
        ELSIF coalesce(cardinality(type_names), 0) = 0 THEN
          ty := 'string';
          l := l || ('untyped:' || src);
        ELSE
          ty := 'string';
          l := l || ('union_type:' || src);
        END IF;
      ELSE
        IF prop ? 'properties' THEN
          ty := 'object';
        ELSIF jsonb_typeof(prop -> 'enum') = 'array' AND jsonb_array_length(prop -> 'enum') > 0 THEN
          SELECT CASE WHEN count(DISTINCT jsonb_typeof(v)) = 1 THEN min(jsonb_typeof(v)) END INTO ty
          FROM jsonb_array_elements(prop -> 'enum') AS v;
          ty := CASE WHEN ty IN ('string', 'number', 'boolean') THEN ty ELSE 'string' END;
          l := l || ('type_inferred:' || src);
        ELSIF prop ?| ARRAY['anyOf', 'oneOf', 'allOf', '$ref', 'not'] THEN
          ty := 'string';
          l := l || ('composite:' || src);
          composite := true;
        ELSE
          ty := 'string';
          l := l || ('untyped:' || src);
        END IF;
    END CASE;

    IF jsonb_typeof(prop -> 'description') = 'string' THEN
      descr := nullif(prop ->> 'description', '');
    ELSIF prop ? 'description' THEN
      l := l || ('description_not_string:' || src);
    END IF;

    allowed := ARRAY['type', 'description', 'enum'];
    IF composite THEN
      allowed := allowed || ARRAY['anyOf', 'oneOf', 'allOf', '$ref', 'not'];
    END IF;
    IF ty = 'object' THEN
      allowed := allowed || ARRAY['properties', 'required'];
      IF prop -> 'additionalProperties' = 'false' THEN
        allowed := allowed || 'additionalProperties'::text;
      END IF;
    ELSIF ty = 'array' THEN
      allowed := allowed || ARRAY['items'];
    END IF;
    SELECT array_agg('keyword:' || src || ':' || k ORDER BY k) INTO extra
    FROM jsonb_object_keys(prop) AS k
    WHERE k <> ALL (allowed);

    IF ty = 'object' THEN
      IF jsonb_typeof(prop -> 'properties') = 'object' AND prop -> 'properties' <> '{}' THEN
        l := l || ('flattened:' || src) || coalesce(extra, '{}');
        IF descr IS NOT NULL THEN
          l := l || ('object_description:' || src);
        END IF;
        out_field := NULL;
        out_losses := l;
        RETURN NEXT;
        RETURN QUERY
          SELECT * FROM pg_temp.signal_fields_walk(prop -> 'properties', prop -> 'required', src || '.', dst || '.');
        CONTINUE;
      END IF;
      ty := 'string';
      l := l || ('free_form_object:' || src);
    ELSIF ty = 'array' THEN
      ty := 'string';
      l := l || ('array:' || src);
      IF jsonb_typeof(prop -> 'items' -> 'enum') = 'array' AND jsonb_array_length(prop -> 'items' -> 'enum') > 0 THEN
        hints := hints || ('(list; each one of: ' || (
          SELECT string_agg(CASE WHEN jsonb_typeof(v) = 'string' THEN v #>> '{}' ELSE v::text END, ', ' ORDER BY o)
          FROM jsonb_array_elements(prop -> 'items' -> 'enum') WITH ORDINALITY AS x(v, o)
        ) || ')');
      ELSE
        hints := hints || '(list)'::text;
      END IF;
    ELSIF ty = 'integer' THEN
      ty := 'number';
      l := l || ('integer:' || src);
    ELSIF ty NOT IN ('string', 'number', 'boolean') THEN
      l := l || ('unknown_type:' || src || ':' || ty);
      ty := 'string';
    END IF;

    vals := prop -> 'enum';
    IF vals IS NOT NULL THEN
      IF ty = 'string' AND jsonb_typeof(vals) = 'array' AND (
        SELECT bool_and(jsonb_typeof(v) = 'string' AND btrim(v #>> '{}') <> '')
          AND count(*) = count(DISTINCT v)
          AND count(*) BETWEEN 2 AND 26
        FROM jsonb_array_elements(vals) AS v
      ) THEN
        ty := 'enum';
        SELECT jsonb_agg(jsonb_build_object('value', v) ORDER BY o) INTO options
        FROM jsonb_array_elements(vals) WITH ORDINALITY AS x(v, o);
      ELSE
        l := l || ('enum_coerced:' || src);
        IF jsonb_typeof(vals) = 'array' AND jsonb_array_length(vals) > 0 THEN
          hints := hints || ('One of: ' || (
            SELECT string_agg(CASE WHEN jsonb_typeof(v) = 'string' THEN v #>> '{}' ELSE v::text END, ', ' ORDER BY o)
            FROM jsonb_array_elements(vals) WITH ORDINALITY AS x(v, o)
          ) || '.');
        END IF;
      END IF;
    END IF;

    out_field := jsonb_strip_nulls(jsonb_build_object(
      'name', dst,
      'type', ty,
      'description', nullif(array_to_string(array_remove(ARRAY[descr] || hints, NULL), ' '), ''),
      'options', options
    ));
    out_losses := l || coalesce(extra, '{}');
    RETURN NEXT;
  END LOOP;
END
$$;
--> statement-breakpoint

-- `{"fields": [...], "losses": [...], "overLimits": [...]}` for one stored schema.
CREATE OR REPLACE FUNCTION pg_temp.signal_fields_from_schema(schema jsonb) RETURNS jsonb
LANGUAGE plpgsql AS $$
DECLARE
  l text[] := '{}';
  over text[] := '{}';
  fields jsonb := '[]';
  seen text[] := '{}';
  kept text[];
  walked jsonb;
  w record;
  nm text;
  base text;
  i int;
  extra text[];
BEGIN
  IF jsonb_typeof(schema) IS DISTINCT FROM 'object'
    OR jsonb_typeof(schema -> 'properties') IS DISTINCT FROM 'object'
    OR schema -> 'properties' = '{}'
  THEN
    RETURN jsonb_build_object(
      'fields', '[{"name": "description", "type": "string"}]'::jsonb,
      'losses', '["no_properties"]'::jsonb,
      'overLimits', '[]'::jsonb
    );
  END IF;

  IF schema ? 'type' AND schema ->> 'type' IS DISTINCT FROM 'object' THEN
    l := l || ('top_level_type:' || (schema -> 'type')::text);
  END IF;
  SELECT array_agg('top_level_keyword:' || k ORDER BY k) INTO extra
  FROM jsonb_object_keys(schema) AS k
  WHERE k NOT IN ('type', 'properties', 'required')
    AND NOT (k = 'additionalProperties' AND schema -> k = 'false');
  l := l || coalesce(extra, '{}');
  IF schema ? 'required' AND jsonb_typeof(schema -> 'required') <> 'array' THEN
    l := l || 'required_invalid'::text;
  ELSIF jsonb_typeof(schema -> 'required') = 'array' THEN
    SELECT array_agg('required_unknown:' || v ORDER BY o) INTO extra
    FROM jsonb_array_elements_text(schema -> 'required') WITH ORDINALITY AS r(v, o)
    WHERE NOT schema -> 'properties' ? v;
    l := l || coalesce(extra, '{}');
  END IF;

  SELECT jsonb_agg(jsonb_build_object('f', f, 'ls', to_jsonb(ls), 'src', src) ORDER BY ord) INTO walked
  FROM pg_temp.signal_fields_walk(schema -> 'properties', schema -> 'required', '', '')
    WITH ORDINALITY AS t(f, ls, src, ord);
  -- A field whose path is already a valid name keeps it, so its payload key stays the same; a
  -- renamed field that lands on it takes a suffix instead. Laminar writes a field's explanation
  -- and evidence under `<name>_explanation` and `<name>_evidence`, so no field keeps those.
  SELECT coalesce(array_agg(x ->> 'src'), '{}') INTO kept
  FROM jsonb_array_elements(walked) AS x
  WHERE x -> 'f' ->> 'name' = x ->> 'src' AND x ->> 'src' !~ '_(explanation|evidence)$';

  FOR w IN
    SELECT
      nullif(x -> 'f', 'null') AS f,
      ARRAY(SELECT jsonb_array_elements_text(x -> 'ls')) AS ls,
      x ->> 'src' AS src
    FROM jsonb_array_elements(walked) WITH ORDINALITY AS t(x, ord)
    ORDER BY ord
  LOOP
    l := l || w.ls;
    CONTINUE WHEN w.f IS NULL;
    nm := w.f ->> 'name';
    IF NOT (nm = w.src AND nm = ANY (kept) AND NOT nm = ANY (seen)) THEN
      base := nm;
      i := 2;
      WHILE nm = ANY (seen) OR nm = ANY (kept) OR nm ~ '_(explanation|evidence)$' LOOP
        nm := base || '_' || i;
        i := i + 1;
      END LOOP;
      IF nm <> w.f ->> 'name' THEN
        l := l || ('renamed:' || (w.f ->> 'name') || '->' || nm);
      END IF;
    END IF;
    IF length(nm) > 64 THEN
      over := over || ('name_too_long:' || nm);
    END IF;
    seen := seen || nm;
    fields := fields || jsonb_set(w.f, '{name}', to_jsonb(nm));
  END LOOP;

  IF jsonb_array_length(fields) > 20 THEN
    over := over || ('too_many_fields:' || jsonb_array_length(fields));
  END IF;

  RETURN jsonb_build_object('fields', fields, 'losses', to_jsonb(l), 'overLimits', to_jsonb(over));
END
$$;
--> statement-breakpoint

-- The JSON Schema the evaluator would get from `fields`. Used here only to check that an exact
-- conversion compiles back to the stored schema.
CREATE OR REPLACE FUNCTION pg_temp.signal_fields_to_schema(fields jsonb) RETURNS jsonb
LANGUAGE sql IMMUTABLE AS $$
  SELECT jsonb_build_object(
    'type', 'object',
    'properties', coalesce(jsonb_object_agg(f ->> 'name', jsonb_strip_nulls(jsonb_build_object(
      'type', CASE f ->> 'type' WHEN 'enum' THEN 'string' WHEN 'score' THEN 'integer' ELSE f ->> 'type' END,
      'description', f -> 'description',
      'enum', CASE f ->> 'type'
        WHEN 'enum' THEN (
          SELECT jsonb_agg(o -> 'value' ORDER BY n) FROM jsonb_array_elements(f -> 'options') WITH ORDINALITY AS x(o, n)
        )
        WHEN 'score' THEN (
          SELECT jsonb_agg(n - 1 ORDER BY n) FROM jsonb_array_elements(f -> 'options') WITH ORDINALITY AS x(o, n)
        )
      END
    ))), '{}'),
    'required', coalesce(jsonb_agg(f -> 'name' ORDER BY ord), '[]')
  )
  FROM jsonb_array_elements(fields) WITH ORDINALITY AS t(f, ord)
$$;
--> statement-breakpoint

ALTER TABLE "signals" ADD COLUMN "fields" jsonb DEFAULT '[]'::jsonb NOT NULL;
--> statement-breakpoint
CREATE TEMP TABLE signal_fields_converted AS
SELECT s.id, s.project_id, c -> 'fields' AS fields, jsonb_array_length(c -> 'losses') > 0 AS lossy
FROM "signals" s
CROSS JOIN LATERAL pg_temp.signal_fields_from_schema(s.structured_output_schema) AS c;
--> statement-breakpoint
UPDATE "signals" s SET fields = c.fields FROM signal_fields_converted c WHERE c.id = s.id;
--> statement-breakpoint
-- Each snapshot gets the fields its own schema converts to, so a backfill at an old version has them.
UPDATE "signal_versions"
SET definition = definition || jsonb_build_object(
  'fields', pg_temp.signal_fields_from_schema(definition -> 'structuredOutputSchema') -> 'fields'
);
--> statement-breakpoint
-- A lossy signal now runs on its converted fields: rewrite its schema from them and record the
-- change as a new version, so the Versions tab shows it.
WITH minted AS (
  INSERT INTO "signal_versions" (project_id, signal_id, version, definition)
  SELECT
    c.project_id,
    c.id,
    latest.version + 1,
    latest.definition || jsonb_build_object(
      'fields', c.fields,
      'structuredOutputSchema', pg_temp.signal_fields_to_schema(c.fields)
    )
  FROM signal_fields_converted c
  CROSS JOIN LATERAL (
    SELECT v.version, v.definition
    FROM "signal_versions" v
    WHERE v.project_id = c.project_id AND v.signal_id = c.id
    ORDER BY v.version DESC
    LIMIT 1
  ) latest
  WHERE c.lossy
  RETURNING signal_id, version
)
UPDATE "signals" s
SET
  structured_output_schema = pg_temp.signal_fields_to_schema(c.fields),
  version = coalesce(m.version, s.version)
FROM signal_fields_converted c
LEFT JOIN minted m ON m.signal_id = c.id
WHERE c.id = s.id AND c.lossy;
--> statement-breakpoint
DROP TABLE signal_fields_converted;

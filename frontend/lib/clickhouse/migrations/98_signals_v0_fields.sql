-- `signals_v0` exposes `fields` (the signal's output fields, a JSON list) now that Postgres
-- dropped `structured_output_schema`. The old column stays for queries that name it and is
-- always empty.
DROP VIEW IF EXISTS signals_v0;
CREATE VIEW signals_v0
SQL SECURITY DEFINER
AS SELECT
    id,
    name,
    prompt,
    fields,
    '' AS structured_output_schema,
    metadata,
    llm_model,
    created_at,
    version
FROM pg.signals
WHERE project_id = {project_id:UUID};

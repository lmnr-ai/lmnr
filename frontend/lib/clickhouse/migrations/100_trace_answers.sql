-- Answers to `signal(question, type)` in SQL: one row per trace and question,
-- written by the Signals API workers when an analysis runs. A later answer for the
-- same trace and question replaces the earlier one; a failed run (value NULL) has
-- version 0, so it never replaces an answer, and its rerun replaces it. "Nothing to
-- analyze" (`null` with an `error_code`) has version 1: it replaces a failure but
-- never a real answer, which a later bad read of the trace must not erase.
-- Answers are keyed by `answer_key`, an HMAC of the project and question under a server
-- secret (app-server `AnswerSecret`), never by `project_id`: a query can forge any key it
-- can compute, so a key built from the project id would read other projects' answers.
-- Every read is "these keys × these traces", which is the sort key. `project_id` stays for
-- deleting a project's data.
-- `value` is the JSON-encoded answer, NULL when the run failed (`error_code`
-- says why). Read through `trace_answers_dict` (frontend/instrumentation.ts),
-- never through a view: queries that don't use `signal()` must not pay for it.
CREATE TABLE IF NOT EXISTS trace_answers
(
    project_id UUID,
    answer_key String,
    question_hash String,
    trace_id UUID,
    question String,
    answer_type String,
    value Nullable(String),
    error_code String DEFAULT '',
    explanation String DEFAULT '',
    evidence String DEFAULT '',
    analysis_id UUID,
    run_id UUID,
    created_at DateTime64(9, 'UTC') DEFAULT now64(9, 'UTC'),
    updated_at DateTime64(9, 'UTC') DEFAULT now64(9, 'UTC'),
    version UInt64 MATERIALIZED multiIf(isNull(value), 0, error_code != '', 1, toUInt64(toUnixTimestamp64Nano(updated_at)))
)
ENGINE = ReplacingMergeTree(version)
ORDER BY (answer_key, trace_id);

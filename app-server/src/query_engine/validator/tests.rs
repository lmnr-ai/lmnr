//! Port of `query-engine/tests/test_validation.py`.
//!
//! Per the porting contract we match tested *functionality* 1:1 but drop
//! exact-whitespace assertions: every `assert "..." in result` becomes a
//! whitespace-collapsed substring check via [`contains_ws`]. The Python tests
//! relied on sqlglot's pretty-printer producing specific newline/indent
//! layouts; sqlparser's `Display` differs, so we normalise both sides to
//! single-spaced tokens before comparing.

use super::*;

const SAMPLE_PROJECT_ID: &str = "00000000-0000-0000-0000-000000000123";

/// Collapse all runs of ASCII whitespace to a single space and trim, so a
/// substring assertion is insensitive to the formatter's line breaks / indent.
fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whitespace-agnostic `needle in haystack`.
fn contains_ws(haystack: &str, needle: &str) -> bool {
    norm(haystack).contains(&norm(needle))
}

fn validate(query: &str) -> Result<String, String> {
    QueryValidator::new()
        .with_sql_signal(true)
        .validate_and_secure_query(query, SAMPLE_PROJECT_ID, "{}")
        .map(|validated| validated.query)
}

fn validate_ok(query: &str) -> String {
    validate(query)
        .unwrap_or_else(|e| panic!("expected query to validate, got error: {e}\nquery: {query}"))
}

// ----------------------------------------------------------------------------
// TestTableRegistry
// ----------------------------------------------------------------------------

#[test]
fn test_default_tables_registered() {
    let reg = TableRegistry::new();
    assert!(reg.is_table_allowed("spans"));
    assert!(reg.is_table_allowed("traces"));
    assert!(reg.is_table_allowed("evaluation_datapoints"));
    assert!(reg.is_table_allowed("evaluation_trials"));

    assert!(!reg.is_table_allowed("unknown_table"));
    assert!(!reg.is_table_allowed("traces_v0"));
    assert!(!reg.is_table_allowed("spans_v0"));
    assert!(!reg.is_table_allowed("evaluation_datapoints_v0"));
    assert!(!reg.is_table_allowed("evaluation_trials_v0"));
    assert!(reg.is_table_allowed("signals"));
    assert!(reg.is_table_allowed("evaluations"));
    assert!(reg.is_table_allowed("datasets"));
    assert!(reg.is_table_allowed("dashboards"));
    assert!(reg.is_table_allowed("dashboard_charts"));
    assert!(reg.is_table_allowed("alerts"));
    assert!(reg.is_table_allowed("alert_targets"));
    assert!(reg.is_table_allowed("alert_filters"));
    assert!(reg.is_table_allowed("table_views"));
    assert!(reg.is_table_allowed("agents"));
    assert!(reg.is_table_allowed("agent_versions"));
    // The PostgreSQL engine mirrors the whole schema — never allowlist it.
    assert!(!reg.is_table_allowed("pg"));
    assert!(!reg.is_table_allowed("users"));
    assert!(!reg.is_table_allowed("workspaces"));
    assert!(!reg.is_table_allowed("projects"));
}

#[test]
fn test_spans_table_schema() {
    let reg = TableRegistry::new();
    let spans = reg.get_table_schema("spans").expect("spans schema");
    assert!(spans.allowed_columns.contains("span_id"));
    assert!(spans.allowed_columns.contains("start_time"));
}

#[test]
fn test_traces_table_schema() {
    let reg = TableRegistry::new();
    let traces = reg.get_table_schema("traces").expect("traces schema");
    assert!(traces.allowed_columns.contains("id"));
    assert!(traces.allowed_columns.contains("start_time"));
}

#[test]
fn test_spans_token_detail_columns_allowed() {
    // Qualified references are the only ones checked against the allowlist, so
    // a column missing from `spans_columns` fails only in this form.
    for column in [
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
        "reasoning_tokens",
    ] {
        validate_ok(&format!("SELECT spans.{column} FROM spans"));
    }
}

#[test]
fn test_column_validation() {
    let reg = TableRegistry::new();
    let spans = reg.get_table_schema("spans").expect("spans schema");
    assert!(spans.is_column_allowed("span_id"));
    assert!(spans.is_column_allowed("SPAN_ID")); // case insensitive
    assert!(!spans.is_column_allowed("invalid_column"));
}

// ----------------------------------------------------------------------------
// TestQueryValidator
// ----------------------------------------------------------------------------

#[test]
fn test_validate_basic_spans_select() {
    let result = validate_ok("SELECT span_id, name FROM spans");
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}')")
        ),
        "got: {result}"
    );
}

#[test]
fn test_validate_basic_traces_select() {
    // No time filter ⇒ broad epoch defaults on both bounds.
    let result = validate_ok("SELECT trace_id, start_time FROM traces");
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)) AS traces"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_validate_trace_outputs_select() {
    // Not time-parameterized — only project_id is injected.
    let result = validate_ok("SELECT trace_id, agent_output FROM trace_outputs");
    assert!(
        contains_ws(
            &result,
            &format!("FROM trace_outputs_v0(project_id = '{SAMPLE_PROJECT_ID}') AS trace_outputs")
        ),
        "got: {result}"
    );
}

#[test]
fn test_validate_postgres_entity_tables() {
    let result = validate_ok("SELECT id, name, version FROM signals");
    assert!(
        contains_ws(
            &result,
            &format!("FROM signals_v0(project_id = '{SAMPLE_PROJECT_ID}')")
        ),
        "got: {result}"
    );

    let result = validate_ok(
        "SELECT s.name, e.payload FROM signal_events e JOIN signals s ON s.id = e.signal_id",
    );
    assert!(
        contains_ws(
            &result,
            &format!("JOIN signals_v0(project_id = '{SAMPLE_PROJECT_ID}') AS s")
        ),
        "got: {result}"
    );

    for (query, view) in [
        (
            "SELECT id, name, metadata FROM evaluations",
            "evaluations_v0",
        ),
        ("SELECT id, name, indexed_on FROM datasets", "datasets_v0"),
    ] {
        let result = validate_ok(query);
        assert!(
            contains_ws(
                &result,
                &format!("FROM {view}(project_id = '{SAMPLE_PROJECT_ID}')")
            ),
            "got: {result}"
        );
    }

    let err = validate("SELECT * FROM users").expect_err("pg-mirrored tables stay rejected");
    assert!(err.contains("not allowed"), "got: {err}");
}

#[test]
fn test_schema_advertised_pg_entity_columns_are_allowlisted() {
    validate_ok("SELECT signals.name, signals.version FROM signals");
    validate_ok("SELECT evaluations.group_id, evaluations.metadata FROM evaluations");
    validate_ok("SELECT datasets.indexed_on, datasets.created_at FROM datasets");
    validate_ok("SELECT signal_events.signal_name FROM signal_events");
    validate_ok("SELECT signal_events_all.signal_name FROM signal_events_all");
    validate_ok("SELECT evaluation_datapoints.evaluation_name FROM evaluation_datapoints");
    validate_ok("SELECT dataset_datapoints.dataset_name FROM dataset_datapoints");
    validate_ok("SELECT dataset_datapoint_versions.dataset_name FROM dataset_datapoint_versions");
}

/// Columns the shared schema advertises must also be allowlisted here, or a
/// table-qualified reference to one is rejected as nonexistent even though the
/// `_v0` view exposes it. `spans.events` and `traces.has_browser_session` were
/// advertised without being allowlisted. Only the TABLE-qualified form hits the
/// allowlist, which is why the unqualified spelling always worked.
#[test]
fn test_schema_advertised_columns_are_allowlisted() {
    validate_ok("SELECT spans.events FROM spans");
    validate_ok("SELECT traces.has_browser_session FROM traces");
}

#[test]
fn test_validate_trajectories_select() {
    // Takes `policy` like `traces`, and its start_time bounds.
    let result = validate_ok(
        "SELECT trace_id, trajectory FROM trajectories WHERE trace_id = '00000000-0000-0000-0000-000000000001'",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM trajectories_v0(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDateTime64('1970-01-01 00:00:00', 9), max_start_time = toDateTime64('2099-12-31 00:00:00', 9)) AS trajectories"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_trajectories_time_range_query() {
    let result = validate_ok(
        "SELECT trace_id FROM trajectories WHERE start_time >= '2024-01-01' AND start_time <= '2024-01-02'",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "trajectories_v0(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDateTime64('2024-01-01', 9) - INTERVAL 3 HOUR, max_start_time = toDateTime64('2024-01-02', 9) + INTERVAL 3 HOUR) AS trajectories"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_trajectories_reject_unknown_column() {
    let err = validate("SELECT trajectories.input FROM trajectories")
        .expect_err("input is not a trajectories column");
    assert!(err.contains("input"), "got: {err}");
}

fn roles_of(query: &str) -> String {
    let sql = validate_ok(query);
    let n = norm(&sql);
    let start = n.find("roles = ").expect("no roles in output; got: {n}");
    let after = &n[start + "roles = ".len()..];
    // An array literal, or a lone `{name: Array(...)}` bind.
    let close = if after.starts_with('{') { '}' } else { ']' };
    let end = after.find(close).expect("unterminated roles argument") + 1;
    after[..end].to_string()
}

#[test]
fn test_validate_trajectory_messages_select() {
    // Takes `policy`, the start_time bounds and `roles`; the WHERE stays as written.
    let result = validate_ok(
        "SELECT message FROM trajectory_messages \
         WHERE trace_id = '00000000-0000-0000-0000-000000000001' AND role IN ('user', 'assistant') \
         ORDER BY message_index",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM trajectory_messages_v0(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDateTime64('1970-01-01 00:00:00', 9), max_start_time = toDateTime64('2099-12-31 00:00:00', 9), roles = [toString('user'), toString('assistant')]) AS trajectory_messages"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "role IN ('user', 'assistant')"),
        "got: {result}"
    );
}

#[test]
fn test_trajectory_message_roles_picked_up_from_where() {
    assert_eq!(
        roles_of("SELECT message FROM trajectory_messages WHERE role = 'assistant'"),
        "[toString('assistant')]"
    );
    assert_eq!(
        roles_of(
            "SELECT m.message FROM trajectory_messages AS m \
             WHERE m.trace_id IN (SELECT id FROM traces) AND (m.role = 'user' OR m.role = 'assistant')"
        ),
        "[toString('user'), toString('assistant')]"
    );
    // A lone array bind is the view argument as-is.
    assert_eq!(
        roles_of("SELECT message FROM trajectory_messages WHERE role IN {roles: Array(String)}"),
        "{roles: Array(String)}"
    );
}

#[test]
fn test_trajectory_message_roles_widen_to_sentinel_when_unsafe() {
    // Each of these wants messages of other roles too, or cannot be proven not to,
    // so the view must read every role; the WHERE still filters correctly.
    for q in [
        "SELECT message FROM trajectory_messages WHERE trace_id = '00000000-0000-0000-0000-000000000001'",
        "SELECT message FROM trajectory_messages WHERE role != 'tool'",
        "SELECT message FROM trajectory_messages WHERE role NOT IN ('tool', 'system')",
        "SELECT message FROM trajectory_messages WHERE role = 'user' OR is_output",
        "SELECT message FROM trajectory_messages WHERE lower(role) = 'user'",
        // A per-row column cannot become a scalar view argument.
        "SELECT message FROM trajectory_messages WHERE role = message",
        // Another relation's role must not be borrowed.
        "SELECT m.message FROM trajectory_messages AS m WHERE other.role = 'user'",
    ] {
        assert_eq!(roles_of(q), "[]", "should have widened, query: {q}");
    }
}

#[test]
fn test_trajectory_message_roles_cannot_be_passed_by_user() {
    validate(&format!(
        "SELECT message FROM trajectory_messages_v0(project_id = '{SAMPLE_PROJECT_ID}', roles = ['user'])"
    ))
    .expect_err("_v0 view functions must not be callable directly");
    validate("SELECT message FROM trajectory_messages(roles = ['user'])")
        .expect_err("an allowlisted table must not be usable as a table function");
}

/// `trace_outputs` exposes `start_time`, not `updated_at`. The allowlist used to
/// say the opposite, so a table-qualified `trace_outputs.updated_at` passed
/// validation and then died in ClickHouse with UNKNOWN_IDENTIFIER, while the
/// real `trace_outputs.start_time` was rejected here as a non-existent column.
/// Only the TABLE-qualified form exercises the allowlist — an alias qualifier
/// isn't in the registry, so that path skips the check entirely.
#[test]
fn test_trace_outputs_time_column_is_start_time() {
    validate_ok("SELECT trace_outputs.start_time FROM trace_outputs");

    let err = validate("SELECT trace_outputs.updated_at FROM trace_outputs")
        .expect_err("updated_at is not a trace_outputs column");
    assert!(
        err.contains("Column 'updated_at' does not exist"),
        "got: {err}"
    );
}

#[test]
fn test_validate_evaluation_datapoints_select() {
    // No WHERE: the mandatory args are still supplied, as sentinel + defaults.
    let result = validate_ok("SELECT id, evaluation_id FROM evaluation_datapoints");
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM evaluation_datapoints_v0(project_id = '{SAMPLE_PROJECT_ID}', eval_ids = [], \
                 min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1), \
                 max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)) AS evaluation_datapoints"
            )
        ),
        "got: {result}"
    );
}

/// Rewrite `query` once per name and swap the written name back, so the two
/// outputs are comparable.
fn rewrite_under_both_eval_names(query: &str) -> (String, String) {
    let datapoints = validate_ok(&query.replace("{t}", "evaluation_datapoints"));
    let trials = validate_ok(&query.replace("{t}", "evaluation_trials"))
        .replace("AS evaluation_trials", "AS evaluation_datapoints")
        .replace("evaluation_trials.", "evaluation_datapoints.");
    (datapoints, trials)
}

#[test]
fn test_evaluation_trials_alias_rewrites_like_evaluation_datapoints() {
    for query in [
        "SELECT id, task_id FROM {t}",
        "SELECT {t}.task_version_hash FROM {t}",
        "SELECT {t}.task_id, count() FROM {t} \
         WHERE evaluation_id = {evalId: UUID} AND start_time > '2024-01-01' GROUP BY {t}.task_id",
        "SELECT e.id FROM {t} AS e WHERE e.evaluation_id IN ('0195b6e0-0000-7000-8000-000000000001')",
        "SELECT t.id FROM traces AS t JOIN {t} AS e ON e.trace_id = t.id",
        "SELECT id FROM {t} WHERE trace_id IN (SELECT id FROM traces)",
    ] {
        let (datapoints, trials) = rewrite_under_both_eval_names(query);
        assert_eq!(norm(&datapoints), norm(&trials), "query: {query}");
    }
}

#[test]
fn test_evaluation_trials_alias_is_project_scoped() {
    let result =
        validate_ok("SELECT task_id FROM evaluation_trials WHERE evaluation_id = {evalId: UUID}");
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM evaluation_datapoints_v0(project_id = '{SAMPLE_PROJECT_ID}', \
                 eval_ids = [toUUID({{evalId: UUID}})]"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "AS evaluation_trials"),
        "got: {result}"
    );
    // The name never reaches ClickHouse as a bare relation or a made-up view.
    assert!(!result.contains("evaluation_trials_v0"), "got: {result}");
    assert!(
        !contains_ws(&result, "FROM evaluation_trials "),
        "got: {result}"
    );
}

#[test]
fn test_evaluation_trials_alias_rejections_match_evaluation_datapoints() {
    for name in ["evaluation_datapoints", "evaluation_trials"] {
        // Unknown column, table-function form, shadowing CTE, direct view call.
        for query in [
            format!("SELECT {name}.not_a_column FROM {name}"),
            format!("SELECT id FROM {name}(project_id = 'other-project')"),
            format!("WITH {name} AS (SELECT 1 AS id) SELECT id FROM {name}"),
            format!("SELECT id FROM {name}_v0(project_id = 'other-project')"),
        ] {
            assert!(validate(&query).is_err(), "should reject: {query}");
        }
    }
}

/// Extract the `eval_ids = [...]` fragment of the rewritten
/// `evaluation_datapoints_v0(...)` call, whitespace-normalized.
fn eval_ids_of(query: &str) -> String {
    let sql = validate_ok(query);
    let n = norm(&sql);
    let start = n
        .find("eval_ids = [")
        .expect("no eval_ids in output; got: {n}");
    let after = &n[start + "eval_ids = ".len()..];
    let end = after.find(']').expect("unterminated eval_ids array") + 1;
    after[..end].to_string()
}

#[test]
fn test_eval_ids_picked_up_from_where() {
    // The shape the evaluations page emits, and the case this exists for.
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints \
             WHERE evaluation_id = '0195b6e0-0000-7000-8000-000000000001'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    // A bind placeholder is a scalar, so it hoists like a literal.
    assert_eq!(
        eval_ids_of("SELECT id FROM evaluation_datapoints WHERE evaluation_id = {evalId: UUID}"),
        "[toUUID({evalId: UUID})]"
    );
    // Column on the right-hand side.
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints \
             WHERE '0195b6e0-0000-7000-8000-000000000001' = evaluation_id"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    // Qualified by the relation's own alias.
    assert_eq!(
        eval_ids_of(
            "SELECT e.id FROM evaluation_datapoints AS e \
             WHERE e.evaluation_id = '0195b6e0-0000-7000-8000-000000000001'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints WHERE evaluation_id IN \
             ('0195b6e0-0000-7000-8000-000000000001', '0195b6e0-0000-7000-8000-000000000002')"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001'), \
         toUUID('0195b6e0-0000-7000-8000-000000000002')]"
    );
    // AND keeps the restriction; the unrelated conjunct is ignored.
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints \
             WHERE evaluation_id = '0195b6e0-0000-7000-8000-000000000001' AND index > 5"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    // AND of two restrictions picks the shorter side, not the intersection.
    // {001,002,003} ∩ {003,004} = {003}, but comparing value expressions is
    // unreliable; the shorter set is a conservative superset and only costs
    // scan work.
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints \
             WHERE evaluation_id IN \
             ('0195b6e0-0000-7000-8000-000000000001', \
              '0195b6e0-0000-7000-8000-000000000002', \
              '0195b6e0-0000-7000-8000-000000000003') \
             AND evaluation_id IN \
             ('0195b6e0-0000-7000-8000-000000000003', \
              '0195b6e0-0000-7000-8000-000000000004')"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000003'), \
         toUUID('0195b6e0-0000-7000-8000-000000000004')]"
    );
    // OR of two evaluation_ids restricts to their union.
    assert_eq!(
        eval_ids_of(
            "SELECT id FROM evaluation_datapoints \
             WHERE evaluation_id = '0195b6e0-0000-7000-8000-000000000001' \
             OR evaluation_id = '0195b6e0-0000-7000-8000-000000000002'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001'), \
         toUUID('0195b6e0-0000-7000-8000-000000000002')]"
    );
}

#[test]
fn test_eval_ids_array_placeholder_passed_through() {
    // The bind already *is* the view argument — wrapping it in toUUID is what
    // ClickHouse rejects.
    for q in [
        "SELECT id FROM evaluation_datapoints WHERE evaluation_id IN {ids: Array(UUID)}",
        "SELECT id FROM evaluation_datapoints WHERE evaluation_id IN {evaluationIds: Array(UUID)}",
        "SELECT id FROM evaluation_datapoints WHERE evaluation_id IN ({evaluationIds:Array(UUID)})",
        "SELECT id FROM evaluation_datapoints WHERE evaluation_id IN {evaluationIds:Array(String)}",
    ] {
        let sql = validate_ok(q);
        assert!(
            !contains_ws(&sql, "toUUID({"),
            "array bind must not be wrapped in toUUID; query: {q}\ngot: {sql}"
        );
        assert!(
            contains_ws(&sql, "eval_ids = {") && contains_ws(&sql, "Array("),
            "array bind should be passed through as eval_ids; query: {q}\ngot: {sql}"
        );
    }
}

#[test]
fn test_eval_ids_widen_to_sentinel_when_unsafe() {
    // Each of these legitimately wants rows outside one evaluation, so eval_ids
    // must widen to the sentinel. Narrowing any would silently drop rows.
    for q in [
        // `index > 5` rows belong to other evaluations.
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id = '0195b6e0-0000-7000-8000-000000000001' OR index > 5",
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id != '0195b6e0-0000-7000-8000-000000000001'",
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id NOT IN ('0195b6e0-0000-7000-8000-000000000001')",
        "SELECT id FROM evaluation_datapoints WHERE index > 5",
        // A per-row column cannot become a scalar view argument.
        "SELECT id FROM evaluation_datapoints WHERE evaluation_id = group_id",
        // Another relation's evaluation_id must not be borrowed, even when
        // this relation's evaluation_id is in the SELECT list.
        "SELECT e.id FROM evaluation_datapoints AS e \
         WHERE other.evaluation_id = '0195b6e0-0000-7000-8000-000000000001'",
        "SELECT e.evaluation_id FROM evaluation_datapoints AS e \
         WHERE other.evaluation_id = '0195b6e0-0000-7000-8000-000000000001'",
        // Array bind mixed with a scalar cannot become `[toUUID(<array>), toUUID(x)]`.
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id IN {ids: Array(UUID)} \
         OR evaluation_id = '0195b6e0-0000-7000-8000-000000000001'",
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id IN ({ids: Array(UUID)}, '0195b6e0-0000-7000-8000-000000000001')",
    ] {
        assert_eq!(eval_ids_of(q), "[]", "should have widened, query: {q}");
    }
}

#[test]
fn test_eval_ids_and_bounds_derived_together() {
    // A time-filtered evaluation query gets both narrowings at once.
    let sql = validate_ok(
        "SELECT id FROM evaluation_datapoints \
         WHERE evaluation_id = '0195b6e0-0000-7000-8000-000000000001' \
         AND start_time >= '2026-09-08 00:00:00' AND start_time <= '2026-09-10 00:00:00'",
    );
    let n = norm(&sql);
    assert!(
        n.contains("eval_ids = [toUUID('0195b6e0-0000-7000-8000-000000000001')]"),
        "got: {n}"
    );
    assert!(
        n.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-09-08 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {n}"
    );
    assert!(
        n.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-09-10 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {n}"
    );
}

#[test]
fn test_eval_ids_cannot_be_passed_by_user() {
    // The rewriter is the only thing that may set eval_ids.
    validate(
        "SELECT id FROM evaluation_datapoints_v0(project_id = '00000000-0000-0000-0000-000000000000', eval_ids = [])",
    )
    .expect_err("_v0 view functions must not be callable directly");
    validate("SELECT id FROM evaluation_datapoints(eval_ids = [])")
        .expect_err("an allowlisted table must not be usable as a table function");
}

#[test]
fn test_validate_signal_events_all_select() {
    // No WHERE: the mandatory signal_ids arg is still supplied, as the sentinel.
    let result = validate_ok("SELECT id FROM signal_events_all");
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM signal_events_all_v0(project_id = '{SAMPLE_PROJECT_ID}', signal_ids = []) \
                 AS signal_events_all"
            )
        ),
        "got: {result}"
    );
}

/// Extract the `signal_ids = [...]` fragment of a rewritten `_v0(...)` call,
/// whitespace-normalized. Mirrors [`eval_ids_of`].
fn signal_ids_of(query: &str) -> String {
    let sql = validate_ok(query);
    let n = norm(&sql);
    let start = n
        .find("signal_ids = [")
        .expect("no signal_ids in output; got: {n}");
    let after = &n[start + "signal_ids = ".len()..];
    let end = after.find(']').expect("unterminated signal_ids array") + 1;
    after[..end].to_string()
}

#[test]
fn test_signal_ids_picked_up_from_where() {
    assert_eq!(
        signal_ids_of(
            "SELECT id FROM signal_events_all \
             WHERE signal_id = '0195b6e0-0000-7000-8000-000000000001'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    // A bind placeholder is a scalar, so it hoists like a literal.
    assert_eq!(
        signal_ids_of("SELECT id FROM event_clusters_all WHERE signal_id = {signalId: UUID}"),
        "[toUUID({signalId: UUID})]"
    );
    // Qualified by the relation's own alias.
    assert_eq!(
        signal_ids_of(
            "SELECT s.id FROM signal_events_all AS s \
             WHERE s.signal_id = '0195b6e0-0000-7000-8000-000000000001'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
    // `clusters_v0` pushes signal_ids into its own PREWHERE rather than an
    // internal subquery, but derivation is the same code path.
    assert_eq!(
        signal_ids_of(
            "SELECT id FROM clusters WHERE signal_id = '0195b6e0-0000-7000-8000-000000000001'"
        ),
        "[toUUID('0195b6e0-0000-7000-8000-000000000001')]"
    );
}

#[test]
fn test_signal_ids_widen_to_sentinel_when_unsafe() {
    // `getTraceSignals` deliberately reads every signal that fired on a trace —
    // no signal_id predicate at all — so the no-predicate case must widen. This
    // is the case `signal_ids` exists to not break.
    for q in [
        "SELECT id FROM signal_events WHERE trace_id = '0195b6e0-0000-7000-8000-000000000001'",
        // `severity > 1` rows belong to other signals too.
        "SELECT id FROM signal_events_all \
         WHERE signal_id = '0195b6e0-0000-7000-8000-000000000001' OR severity > 1",
        "SELECT id FROM signal_events_all \
         WHERE signal_id != '0195b6e0-0000-7000-8000-000000000001'",
        "SELECT id FROM event_clusters_all WHERE signal_id NOT IN ('0195b6e0-0000-7000-8000-000000000001')",
        "SELECT id FROM clusters WHERE level > 0",
    ] {
        assert_eq!(signal_ids_of(q), "[]", "should have widened, query: {q}");
    }
}

/// The `cluster_ids` argument the rewriter passed to `signal_events_v0`.
fn cluster_ids_of(query: &str) -> String {
    let n = norm(&validate_ok(query));
    let start =
        n.find("cluster_ids = ").expect("no cluster_ids in output") + "cluster_ids = ".len();
    let end = n[start..].find(") AS").expect("unterminated view call");
    n[start..start + end].to_string()
}

const CLUSTER_A: &str = "0195b6e0-0000-7000-8000-00000000000a";
const CLUSTER_B: &str = "0195b6e0-0000-7000-8000-00000000000b";

#[test]
fn test_cluster_ids_picked_up_from_where() {
    let a = format!("toUUID('{CLUSTER_A}')");
    let b = format!("toUUID('{CLUSTER_B}')");
    for (q, expected) in [
        (
            format!("SELECT id FROM signal_events WHERE has(leaf_clusters, '{CLUSTER_A}')"),
            format!("[{a}]"),
        ),
        (
            format!(
                "SELECT id FROM signal_events e \
                 WHERE e.signal_id = {{signalId: UUID}} AND has(e.clusters, '{CLUSTER_A}')"
            ),
            format!("[{a}]"),
        ),
        (
            format!(
                "SELECT id FROM signal_events WHERE hasAny(clusters, ['{CLUSTER_A}', '{CLUSTER_B}'])"
            ),
            format!("[{a}, {b}]"),
        ),
        (
            format!(
                "SELECT id FROM signal_events \
                 WHERE has(clusters, '{CLUSTER_A}') OR has(leaf_clusters, '{CLUSTER_B}')"
            ),
            format!("[{a}, {b}]"),
        ),
        // The Events table's and the cluster histogram's own shapes.
        (
            "SELECT id FROM signal_events WHERE hasAny(clusters, {clusterIds:Array(UUID)})"
                .to_string(),
            "{clusterIds: Array(UUID)}".to_string(),
        ),
        (
            "SELECT id FROM signal_events WHERE has(leaf_clusters, {clusterId: UUID})".to_string(),
            "[toUUID({clusterId: UUID})]".to_string(),
        ),
    ] {
        assert_eq!(cluster_ids_of(&q), expected, "query: {q}");
    }
}

#[test]
fn test_cluster_ids_widen_to_sentinel_when_unsafe() {
    for q in [
        "SELECT id FROM signal_events WHERE signal_id = {signalId: UUID}".to_string(),
        // Events outside the cluster are exactly what these select.
        format!("SELECT id FROM signal_events WHERE NOT has(clusters, '{CLUSTER_A}')"),
        format!("SELECT id FROM signal_events WHERE has(clusters, '{CLUSTER_A}') = 0"),
        format!("SELECT id FROM signal_events WHERE has(clusters, '{CLUSTER_A}') OR severity > 1"),
        // `outsideShownClustersCondition`: a subquery is never hoisted.
        "SELECT id FROM signal_events WHERE NOT hasAny(leaf_clusters, (SELECT groupArray(id) FROM clusters))"
            .to_string(),
        "SELECT id FROM signal_events WHERE hasAny(clusters, (SELECT groupArray(id) FROM clusters))"
            .to_string(),
        // Another relation's column, a per-row value, or a non-cluster array.
        format!(
            "SELECT e.id FROM signal_events e JOIN signal_events o ON o.trace_id = e.trace_id \
             WHERE has(o.clusters, '{CLUSTER_A}')"
        ),
        "SELECT id FROM signal_events WHERE has(clusters, trace_id)".to_string(),
        format!("SELECT id FROM signal_events WHERE has(cluster_details, '{CLUSTER_A}')"),
        format!("SELECT id FROM signal_events WHERE hasAll(clusters, ['{CLUSTER_A}'])"),
        "SELECT id FROM signal_events WHERE hasAny(clusters, [])".to_string(),
    ] {
        assert_eq!(cluster_ids_of(&q), "[]", "should have widened, query: {q}");
    }
}

#[test]
fn test_cluster_ids_only_on_signal_events() {
    let result = validate_ok(&format!(
        "SELECT id FROM signal_events_all WHERE has(clusters, '{CLUSTER_A}')"
    ));
    assert!(!result.contains("cluster_ids"), "got: {result}");
    assert!(result.contains("signal_events_all_v0("), "got: {result}");
    validate(
        "SELECT id FROM signal_events_v0(project_id = '00000000-0000-0000-0000-000000000000', \
         signal_ids = [], cluster_ids = [])",
    )
    .expect_err("_v0 view functions must not be callable directly");
}

#[test]
fn test_signal_ids_cannot_be_passed_by_user() {
    // The rewriter is the only thing that may set signal_ids.
    validate(
        "SELECT id FROM signal_events_all_v0(project_id = '00000000-0000-0000-0000-000000000000', signal_ids = [])",
    )
    .expect_err("_v0 view functions must not be callable directly");
    validate("SELECT id FROM signal_events_all(signal_ids = [])")
        .expect_err("an allowlisted table must not be usable as a table function");
}

#[test]
fn test_reject_write_operations() {
    // Write operations sqlparser parses as a non-Query statement: rejected by
    // the SELECT-only security gate with the canonical message.
    let select_only_rejected = [
        "INSERT INTO spans VALUES (1, 'test')",
        "UPDATE spans SET span_name = 'test'",
        "DELETE FROM spans WHERE span_id = 'test'",
        "DROP TABLE spans",
        "TRUNCATE TABLE spans",
        "ALTER TABLE spans DROP COLUMN span_name",
        "ALTER TABLE spans RENAME COLUMN span_name TO new_name",
        "ALTER TABLE spans ADD COLUMN new_column INT",
        "UPDATE spans SET span_name = 'test' WHERE 1=1",
    ];
    for query in select_only_rejected {
        let err = validate(query).expect_err(&format!("expected rejection for: {query}"));
        assert!(
            err.contains("Only SELECT statements are allowed"),
            "query {query} gave wrong error: {err}"
        );
    }

    // ClickHouse mutation syntax (`ALTER TABLE ... DELETE/UPDATE`) is not part
    // of sqlparser's ClickHouse grammar, so it's rejected at parse time rather
    // than by the SELECT-only gate. Either way the write op never validates —
    // that is the security property the Python test asserted.
    let parse_rejected = [
        "ALTER TABLE spans DELETE WHERE 1=1",
        "ALTER TABLE spans UPDATE span_name = 'test' WHERE 1=1",
    ];
    for query in parse_rejected {
        assert!(
            validate(query).is_err(),
            "write op should be rejected: {query}"
        );
    }
}

#[test]
fn test_reject_unknown_table() {
    let err = validate("SELECT * FROM unknown_table").expect_err("should reject unknown table");
    assert!(err.contains("not allowed"), "got: {err}");
}

/// Raw trajectory storage applies no access policy (no PII masking), so the
/// editor must never reach it.
#[test]
fn test_reject_trajectory_tables() {
    for query in [
        "SELECT * FROM trajectory_content",
        "SELECT * FROM default.trajectory_content",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("not allowed"), "{query}: {err}");
    }
}

#[test]
fn test_reject_non_select() {
    let err = validate("SHOW TABLES").expect_err("should reject SHOW TABLES");
    assert!(
        err.contains("Only SELECT statements are allowed"),
        "got: {err}"
    );
}

#[test]
fn test_reject_ch_system_tables() {
    let err = validate("SELECT * FROM system.users").expect_err("should reject system.users");
    assert!(err.contains("not allowed"), "got: {err}");
}

#[test]
fn test_reject_dangerous_functions() {
    let dangerous_queries = [
        "SELECT url('http://attacker.com') FROM spans",
        "SELECT file('/etc/passwd') FROM spans",
        "SELECT * FROM remote('attacker.com', 'db', 'table')",
        "SELECT * FROM remoteSecure('attacker.com', 'db', 'table')",
        "SELECT * FROM s3('http://bucket/key')",
        "SELECT * FROM mysql('host', 'db', 'table', 'user', 'pass')",
        "SELECT * FROM postgresql('host', 'db', 'table', 'user', 'pass')",
    ];

    for query in dangerous_queries {
        let err = validate(query).expect_err(&format!("expected rejection for: {query}"));
        assert!(err.contains("not allowed"), "query {query} gave: {err}");
    }
}

#[test]
fn test_allow_safe_functions() {
    let safe_queries = [
        "SELECT countIf(status = 'ERROR') FROM spans",
        "SELECT sum(total_cost) FROM spans",
        "SELECT toStartOfInterval(start_time, INTERVAL 5 MINUTE) AS t FROM spans",
        "SELECT quantile(0.9)(duration) FROM spans",
    ];

    for query in safe_queries {
        validate(query).unwrap_or_else(|e| panic!("safe query rejected: {query}\nerror: {e}"));
    }
}

#[test]
fn test_reject_project_id_access() {
    let err = validate("SELECT span_id, project_id FROM spans")
        .expect_err("should reject project_id access");
    assert!(
        err.contains("Column 'project_id' does not exist"),
        "got: {err}"
    );
}

#[test]
fn test_reject_project_id_access_in_filter() {
    let err = validate(
        "SELECT span_id FROM spans WHERE project_id = '01234567-89ab-4def-8123-456789abcdef'",
    )
    .expect_err("should reject project_id access");
    assert!(
        err.contains("Column 'project_id' does not exist"),
        "got: {err}"
    );
}

#[test]
fn test_reject_invalid_column() {
    let err = validate("SELECT spans.invalid_column FROM spans")
        .expect_err("should reject invalid column");
    assert!(
        err.contains("Column 'invalid_column' does not exist"),
        "got: {err}"
    );
}

#[test]
fn test_clusters_path_is_not_exposed() {
    // `path` is internal machinery -- it expands a trace's leaf-only cluster_ids
    // into leaf + ancestors inside the views, and lives only as a `clusters_dict`
    // attribute. Callers walk the hierarchy with `parent_id`, which stays exposed.
    let err = validate("SELECT clusters.path FROM clusters")
        .expect_err("clusters.path must not be queryable");
    assert!(err.contains("Column 'path' does not exist"), "got: {err}");
    // Unqualified, it gets past the column check (which only resolves qualified
    // names) and then fails in ClickHouse, because `clusters_v0` no longer
    // selects it -- the registry and the view have to drop it together.
    validate("SELECT path FROM clusters").expect("bare column names are not table-resolved");
    // Being an array column, exposing it would also have made this legal.
    validate("SELECT x FROM clusters ARRAY JOIN path AS x")
        .expect_err("ARRAY JOIN on clusters.path must not be legal");
    // The hierarchy is still walkable.
    validate("SELECT id, parent_id, level FROM clusters").expect("parent_id stays exposed");
}

#[test]
fn test_cte_with_spans() {
    let query = r#"
        WITH span_stats AS (
            SELECT span_id, COUNT(*) as count
            FROM spans
            GROUP BY span_id
        )
        SELECT * FROM span_stats
        "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "FROM __lmnr_cte_span_stats AS span_stats"),
        "got: {result}"
    );
}

#[test]
fn test_subquery_with_spans() {
    let query = r#"
        SELECT * FROM (
            SELECT span_id, COUNT(*) as count
            FROM spans
            GROUP BY span_id
        ) span_stats
        "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "AS span_stats") || contains_ws(&result, ") span_stats"),
        "got: {result}"
    );
}

#[test]
fn test_join_with_allowed_tables() {
    let query = r#"
        SELECT s.span_id, t.trace_id
        FROM spans s
        JOIN traces t ON s.trace_id = t.trace_id
        "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS s")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "JOIN traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)) AS t"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_complex_nested_query() {
    let query = r#"
        SELECT s1.span_id, s1.start_time
        FROM spans s1
        WHERE s1.trace_id IN (
            SELECT trace_id
            FROM spans s2
            WHERE s2.name = 'test'
        )
        "#;
    let result = validate_ok(query);
    let spans_v1_count = result.matches("spans_v1").count();
    assert!(
        spans_v1_count >= 2,
        "expected >=2 spans_v1, got {spans_v1_count} in: {result}"
    );
    let project_filter_count = result
        .matches(&format!("project_id = '{SAMPLE_PROJECT_ID}'"))
        .count();
    assert!(
        project_filter_count >= 2,
        "expected >=2 project filters, got {project_filter_count} in: {result}"
    );
}

// ----------------------------------------------------------------------------
// TestExpectedQueryTransformations
// ----------------------------------------------------------------------------

#[test]
fn test_basic_spans_query_transformation() {
    let result = validate_ok("SELECT span_id, name FROM spans");
    assert!(
        contains_ws(
            &result,
            &format!("spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "SELECT span_id, name FROM"),
        "got: {result}"
    );
}

#[test]
fn test_spans_with_where_clause() {
    let result = validate_ok("SELECT span_id FROM spans WHERE name = 'test_span'");
    assert!(
        contains_ws(
            &result,
            &format!("spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "WHERE name = 'test_span'"),
        "got: {result}"
    );
}

#[test]
fn test_spans_with_order_by_and_limit() {
    let result = validate_ok("SELECT span_id FROM spans ORDER BY start_time DESC LIMIT 10");
    assert!(
        contains_ws(
            &result,
            &format!("spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "ORDER BY start_time DESC"),
        "got: {result}"
    );
    assert!(contains_ws(&result, "LIMIT 10"), "got: {result}");
}

#[test]
fn test_spans_time_range_query() {
    // Time filters on spans must NOT be pushed into a view function (only
    // traces gets time bounds); the WHERE clause stays intact on the query.
    // Fixture adapted from sqlglot's `interval '1 hour'` to the equivalent
    // `INTERVAL 1 HOUR` that sqlparser's ClickHouse dialect parses — same
    // functionality (interval predicate stays in the WHERE, not pushed to a
    // view function).
    let result = validate_ok(
        "SELECT start_time FROM spans WHERE start_time > now() - INTERVAL 1 HOUR LIMIT 1",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "SELECT start_time FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans"
            )
        ),
        "got: {result}"
    );
    // The interval predicate is preserved on the query (not lifted into the view fn).
    let after_from = result.split("spans_v1").last().unwrap_or("");
    assert!(
        contains_ws(after_from, "start_time > now() - INTERVAL 1 HOUR"),
        "interval predicate missing in: {result}"
    );
    assert!(contains_ws(&result, "LIMIT 1"), "got: {result}");
}

#[test]
fn test_traces_time_range_query() {
    // start_time >= lower bound; end_time <= upper bound (end_time upper is also
    // a start_time upper because end_time >= start_time). Both padded ±3h. The
    // original WHERE stays intact on the query.
    let result = validate_ok(
        "SELECT trace_id, duration FROM traces WHERE start_time >= '2024-01-01' AND end_time <= '2024-01-02'",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2024-01-01', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2024-01-02', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)) AS traces"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            "WHERE start_time >= '2024-01-01' AND end_time <= '2024-01-02'"
        ),
        "original WHERE dropped: {result}"
    );
}

#[test]
fn test_traces_time_range_query_between() {
    let result = validate_ok(
        "SELECT trace_id, duration FROM traces WHERE start_time BETWEEN '2024-01-01' AND '2024-01-02'",
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2024-01-01', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2024-01-02', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)) AS traces"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_multiple_tables_in_join() {
    let query = r#"
        SELECT s.span_id, t.duration, e.name as event_name
        FROM spans s
        JOIN traces t ON s.trace_id = t.trace_id
        LEFT JOIN signal_events se ON s.span_id = se.span_id
        "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS s")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)) AS t"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "signal_events_v0(project_id = '{SAMPLE_PROJECT_ID}', signal_ids = [], cluster_ids = []) AS se"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_query_parameters_intact() {
    let query = r#"
SELECT
    name,
    COUNT(span_id) AS value
FROM spans
WHERE
    start_time >= {start_time:DateTime64}
    AND start_time <= {end_time:DateTime64}
GROUP BY name
ORDER BY value DESC
LIMIT 5
"#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            "WHERE start_time >= {start_time: DateTime64} AND start_time <= {end_time: DateTime64}"
        ),
        "got: {result}"
    );
}

#[test]
fn test_query_parameters_complex_query_parameters_intact() {
    let query = r#"
SELECT
    toStartOfInterval(start_time, INTERVAL 5 MINUTE) AS time,
    model,
    quantile(0.9)(end_time - start_time) AS value
FROM spans
WHERE
    model != '<null>'
    AND span_type IN (0, 1)
    AND start_time >= {start_time:DateTime64}
    AND start_time <= {end_time:DateTime64}
GROUP BY time, model
ORDER BY time
WITH FILL
FROM (
    toStartOfInterval({start_time:DateTime64}, INTERVAL 5 MINUTE)
)
TO (
    toStartOfInterval({start_time:DateTime64}, INTERVAL 5 MINUTE)
)
STEP INTERVAL 5 MINUTE
"#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            "WHERE model <> '<null>' AND span_type IN (0, 1) AND start_time >= {start_time: DateTime64} AND start_time <= {end_time: DateTime64}"
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            "WITH FILL FROM (toStartOfInterval({start_time: DateTime64}, INTERVAL 5 MINUTE)) TO (toStartOfInterval({start_time: DateTime64}, INTERVAL 5 MINUTE))"
        ),
        "got: {result}"
    );
}

#[test]
fn test_cte_join_traces_and_spans_group_by_user_id() {
    let query = r#"
WITH
  trace_pivot AS (
    SELECT
      toString(user_id) AS user_id,
      sum(end_time - start_time) AS total_duration
    FROM traces
    WHERE
      start_time >= toDateTime('2025-08-06 00:00:00')
      AND start_time <  toDateTime('2025-08-09 00:00:00')
    group by user_id
  ),
  spans_pivot AS (
    SELECT
      toString(user_id) AS user_id,
      sumIf((end_time - start_time),
            name IN ('llm_api_handler','llm_api_handler_with_router_and_fallback')) AS llm_duration,
      sumIf((end_time - start_time),
            name = 'scrape_website') AS scrape_duration,
      sumIf((end_time - start_time),
            name = 'take_scrolling_screenshot') AS screenshot_duration
    FROM spans
    WHERE start_time >= toDateTime('2025-08-06 00:00:00')
      AND start_time <  toDateTime('2025-08-09 00:00:00')
    group by user_id
  )
SELECT
  *
FROM trace_pivot
LEFT JOIN spans_pivot USING (user_id)
"#;
    let result = validate_ok(query);

    // The traces CTE's WHERE (`start_time >= .. AND start_time < ..`) is pushed
    // into the view bounds, padded ±3h; the `<` upper bound has no bucket so it's
    // used as-is.
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64(toDateTime('2025-08-06 00:00:00'), 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64(toDateTime('2025-08-09 00:00:00'), 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)) AS traces"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    // WHERE bounds preserved on both CTEs.
    assert!(
        contains_ws(
            &result,
            "start_time >= toDateTime('2025-08-06 00:00:00') AND start_time < toDateTime('2025-08-09 00:00:00')"
        ),
        "got: {result}"
    );
    // USING (user_id) join preserved.
    assert!(contains_ws(&result, "USING(user_id)"), "got: {result}");
}

#[test]
fn test_with_fill_simple_query() {
    let query = r#"
SELECT
    toStartOfMinute(start_time) as time_bucket,
    COUNT(*) as span_count
FROM spans
WHERE start_time >= '2024-01-01'
GROUP BY toStartOfMinute(start_time)
ORDER BY time_bucket WITH FILL STEP INTERVAL 1 MINUTE
"#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
}

#[test]
fn test_nested_cte_shadowing_protected_table_rejected() {
    // A CTE named `spans` defined in an inner scope must not make the outer
    // `FROM spans` (the real physical table) skip project-scoping. We reject the
    // collision outright so the outer reference can never escape the rewrite.
    let query = r#"
        SELECT * FROM spans
        WHERE trace_id IN (
          WITH spans AS (SELECT trace_id FROM traces)
          SELECT trace_id FROM spans
        )
    "#;
    let err = validate(query).expect_err("CTE shadowing a protected table must be rejected");
    assert!(
        err.contains("collides with a protected table name"),
        "got: {err}"
    );
}

#[test]
fn test_cte_shadowing_protected_table_top_level_rejected() {
    // Same collision at the top level.
    let query = r#"
        WITH spans AS (SELECT trace_id FROM traces)
        SELECT trace_id FROM spans
    "#;
    let err = validate(query).expect_err("CTE shadowing a protected table must be rejected");
    assert!(
        err.contains("collides with a protected table name"),
        "got: {err}"
    );
}

#[test]
fn test_cte_with_safe_name_still_allowed() {
    // A CTE whose name doesn't collide with a protected table is unaffected;
    // the inner `spans` reference is still rewritten to the scoped view.
    let query = r#"
        WITH span_ids AS (SELECT trace_id FROM spans)
        SELECT trace_id FROM span_ids
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "FROM __lmnr_cte_span_ids AS span_ids"),
        "got: {result}"
    );
}

#[test]
fn test_reject_typed_dict_and_join_get_functions() {
    // Typed / suffixed variants of the dictionary + joinGet families must be
    // blocked by prefix, not just the bare names — they can read another
    // project's data out of a `(project_id, ...)`-keyed dictionary.
    let blocked = [
        "SELECT dictGetString('shared_content_dict', 'content', tuple(1, 2)) FROM spans",
        "SELECT dictGetUInt64('d', 'a', 1) FROM spans",
        "SELECT dictGetOrDefault('d', 'a', 1, 0) FROM spans",
        "SELECT dictGetHierarchy('d', 1) FROM spans",
        "SELECT dictIsIn('d', 1, 2) FROM spans",
        "SELECT joinGet('j', 'a', 1) FROM spans",
        "SELECT joinGetOrNull('j', 'a', 1) FROM spans",
    ];
    for query in blocked {
        let err = validate(query).expect_err(&format!("expected rejection for: {query}"));
        assert!(err.contains("not allowed"), "query {query} gave: {err}");
    }
}

#[test]
fn test_reject_info_disclosure_functions() {
    let blocked = [
        "SELECT currentDatabase() FROM spans",
        "SELECT currentUser() FROM spans",
        "SELECT hostName() FROM spans",
        "SELECT getSetting('max_threads') FROM spans",
        "SELECT version() FROM spans",
        "SELECT VERSION() FROM spans",
        "SELECT `version`() FROM spans",
        "SELECT name FROM spans WHERE startsWith(version(), '26')",
        "SELECT name FROM (SELECT name, serverUUID() AS u FROM spans)",
        "WITH currentRoles() AS r SELECT r FROM spans",
        "SELECT r FROM spans ARRAY JOIN currentRoles() AS r",
        "SELECT r FROM spans ARRAY JOIN current_schemas(true) AS r",
        "SELECT getServerSetting('max_connections') FROM spans",
        "SELECT getSettingOrDefault('a', 1) FROM spans",
        "SELECT initialQueryID() FROM spans",
        "SELECT initial_query_id() FROM spans",
        "SELECT user() FROM spans",
        "SELECT DATABASE() FROM spans",
        "SELECT globalVariable('version') FROM spans",
        "SELECT getClientHTTPHeader('User-Agent') FROM spans",
        "SELECT hasColumnInTable('a', 'b', 'c') FROM spans",
    ];
    for query in blocked {
        let err = validate(query).expect_err(&format!("expected rejection for: {query}"));
        assert!(err.contains("not allowed"), "query {query} gave: {err}");
    }
}

#[test]
fn test_server_info_function_names_are_still_usable_as_names() {
    for query in [
        "SELECT name AS version FROM spans ORDER BY version",
        "SELECT user, count() FROM (SELECT name AS user FROM spans) GROUP BY user",
        "WITH version AS (SELECT name FROM spans) SELECT name FROM version",
        "WITH user AS (SELECT name FROM spans) SELECT u.name FROM user AS u",
        "SELECT v FROM (SELECT groupArray(name) AS version FROM spans) ARRAY JOIN version AS v",
    ] {
        validate(query).unwrap_or_else(|e| panic!("query: {query}\nunexpectedly rejected: {e}"));
    }
}

#[test]
fn test_reject_allowlisted_table_as_table_function() {
    // Presenting an allowlisted table name with arg qualifiers must be rejected
    // rather than left as a bare, unscoped relation.
    let err = validate("SELECT * FROM spans(1)")
        .expect_err("allowlisted table used as a table function must be rejected");
    assert!(
        err.contains("cannot be used as a table function"),
        "got: {err}"
    );
}

#[test]
fn test_in_with_array_placeholder_unparenthesized() {
    // Bare `IN {p:Array(...)}` (no parens) is what the frontend sends; upstream
    // sqlparser can't parse it, so we wrap it. Both the bare and parenthesized
    // forms must validate and preserve the placeholder verbatim.
    let bare = r#"
        SELECT span_id FROM spans
        WHERE span_id IN {spanIds: Array(UUID)}
    "#;
    let result = validate_ok(bare);
    assert!(
        contains_ws(&result, "span_id IN ({spanIds: Array(UUID)})"),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
}

#[test]
fn test_in_with_array_placeholder_full_query() {
    // The exact failing query shape from the bug report.
    let query = r#"
        SELECT
          span_id as spanId,
          if(span_type = 'TOOL', input, output) as data,
          name
        FROM spans
        WHERE trace_id = {traceId: UUID}
          AND span_id IN {spanIds: Array(UUID)}
          AND span_type IN ('LLM', 'CACHED', 'TOOL', 'EXECUTOR', 'EVALUATOR')
          AND start_time >= {startDate: String}
        AND start_time <= {endDate: String}
    "#;
    let result = validate_ok(query);
    // Placeholder list preserved; literal `IN (...)` list untouched.
    assert!(
        contains_ws(&result, "span_id IN ({spanIds: Array(UUID)})"),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            "span_type IN ('LLM', 'CACHED', 'TOOL', 'EXECUTOR', 'EVALUATOR')"
        ),
        "got: {result}"
    );
}

#[test]
fn test_in_placeholder_inside_string_literal_not_rewritten() {
    // A brace group that only appears inside a string literal must NOT be
    // treated as a placeholder list — the tokenizer makes it opaque, so the
    // `IN ('...')` here stays a normal literal list.
    let query = r#"
        SELECT span_id FROM spans
        WHERE name IN ('a IN {not a placeholder}', 'b')
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(&result, "name IN ('a IN {not a placeholder}', 'b')"),
        "got: {result}"
    );
}

#[test]
fn test_not_in_with_array_placeholder() {
    let query = r#"
        SELECT span_id FROM spans
        WHERE span_id NOT IN {spanIds: Array(UUID)}
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(&result, "span_id NOT IN ({spanIds: Array(UUID)})"),
        "got: {result}"
    );
}

#[test]
fn test_in_with_bare_scalar_literal() {
    // ClickHouse accepts a bare single value after IN (it wraps it in a tuple).
    let result = validate_ok("SELECT span_id FROM spans WHERE input_tokens IN 5");
    assert!(contains_ws(&result, "input_tokens IN (5)"), "got: {result}");
}

#[test]
fn test_in_with_bare_string_literal() {
    let result = validate_ok("SELECT span_id FROM spans WHERE span_type IN 'TOOL'");
    assert!(
        contains_ws(&result, "span_type IN ('TOOL')"),
        "got: {result}"
    );
}

#[test]
fn test_in_with_bare_function_call() {
    // `IN power(2, 3)` — the RHS is a full expression, not a parenthesized list.
    let result = validate_ok("SELECT span_id FROM spans WHERE input_tokens IN power(2, 3)");
    assert!(
        contains_ws(&result, "input_tokens IN (power(2, 3))"),
        "got: {result}"
    );
}

#[test]
fn test_in_with_bare_name_rhs_rejected() {
    // ClickHouse resolves a lone name after IN to a column only when one is in
    // scope, and to a whole table otherwise, so the validator cannot tell which.
    let err = validate("SELECT span_id FROM spans WHERE span_id IN parent_span_id").unwrap_err();
    assert!(err.contains("IN must be followed by"), "got: {err}");
}

#[test]
fn test_not_in_with_bare_function_call() {
    let result = validate_ok("SELECT span_id FROM spans WHERE input_tokens NOT IN power(2, 3)");
    assert!(
        contains_ws(&result, "input_tokens NOT IN (power(2, 3))"),
        "got: {result}"
    );
}

#[test]
fn test_in_with_interval_rhs_cross_feature() {
    // Exercises BOTH the optional-interval-qualifier dialect AND the bare-IN
    // expression parse together: `toIntervalDay(1) IN INTERVAL 1 day`.
    let result =
        validate_ok("SELECT span_id FROM spans WHERE toIntervalDay(1) IN INTERVAL 1 day LIMIT 1");
    assert!(
        contains_ws(&result, "toIntervalDay(1) IN (INTERVAL 1 DAY)"),
        "got: {result}"
    );
}

#[test]
fn test_in_bare_rhs_does_not_swallow_trailing_and() {
    // The bare RHS is parsed at BETWEEN precedence, so a following `AND` is a
    // separate predicate — not absorbed into the IN operand.
    let result =
        validate_ok("SELECT span_id FROM spans WHERE input_tokens IN 5 AND span_type = 'LLM'");
    assert!(contains_ws(&result, "input_tokens IN (5)"), "got: {result}");
    assert!(contains_ws(&result, "span_type = 'LLM'"), "got: {result}");
}

#[test]
fn test_in_with_blocked_function_rhs_still_rejected() {
    // The parse_infix override only changes parsing; the validator still scans
    // the parsed InList RHS, so a blocked function there is rejected.
    let err = validate("SELECT span_id FROM spans WHERE span_id IN url('http://evil')")
        .expect_err("blocked function in IN RHS must be rejected");
    assert!(
        err.to_lowercase().contains("url") || err.contains("blocked"),
        "got: {err}"
    );
}

#[test]
fn test_array_join_column_not_rewritten() {
    // `ARRAY JOIN clusters AS cluster_id` unnests the `clusters` ARRAY column of
    // signal_events — `clusters` here is a column, NOT the `clusters` table, so
    // it must be left untouched even though a `clusters` table exists. Only the
    // real FROM table (`signal_events`) is rewritten to its scoped view.
    let query = r#"
        SELECT DISTINCT cluster_id
        FROM signal_events
        ARRAY JOIN clusters AS cluster_id
        WHERE signal_id = {signalId: UUID}
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM signal_events_v0(project_id = '{SAMPLE_PROJECT_ID}', \
                 signal_ids = [toUUID({{signalId: UUID}})], cluster_ids = []) AS signal_events"
            )
        ),
        "got: {result}"
    );
    // The array column stays a bare `clusters`, NOT `clusters_v0(...)`.
    assert!(
        contains_ws(&result, "ARRAY JOIN clusters AS cluster_id"),
        "got: {result}"
    );
    assert!(!result.contains("clusters_v0"), "got: {result}");
}

#[test]
fn test_agent_versions_column_and_table_in_one_query() {
    // `traces.agent_versions` (the ARRAY JOIN column) shares its name with the
    // `agent_versions` table; only the joined table is rewritten.
    let query = r#"
        SELECT av.shown_version_hash, uniqExact(t.id)
        FROM traces t
        ARRAY JOIN agent_versions AS v
        JOIN agent_versions av ON av.version_hash = tupleElement(v, 'version_hash')
        GROUP BY av.shown_version_hash
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("JOIN agent_versions_v0(project_id = '{SAMPLE_PROJECT_ID}') AS av")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "ARRAY JOIN agent_versions AS v"),
        "got: {result}"
    );
}

#[test]
fn test_left_array_join_column_not_rewritten() {
    let query = r#"
        SELECT cluster_id
        FROM signal_events
        LEFT ARRAY JOIN clusters AS cluster_id
        WHERE signal_id = {signalId: UUID}
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(&result, "LEFT ARRAY JOIN clusters AS cluster_id"),
        "got: {result}"
    );
    assert!(!result.contains("clusters_v0"), "got: {result}");
}

#[test]
fn test_array_join_does_not_shadow_real_clusters_table() {
    // A query that ARRAY JOINs the `clusters` column AND separately selects from
    // the real `clusters` table: only the table reference is rewritten, the
    // array-join column is left alone (span-keyed, so the two don't conflate).
    let query = r#"
        SELECT c.id
        FROM clusters c
        WHERE c.id IN (
            SELECT cluster_id
            FROM signal_events
            ARRAY JOIN clusters AS cluster_id
            WHERE signal_id = {signalId: UUID}
        )
    "#;
    let result = validate_ok(query);
    // The real FROM table is scoped. `c.id IN (...)` doesn't restrict `c`'s own
    // signal_id, so signal_ids widens to the sentinel.
    assert!(
        contains_ws(
            &result,
            &format!("FROM clusters_v0(project_id = '{SAMPLE_PROJECT_ID}', signal_ids = []) AS c")
        ),
        "got: {result}"
    );
    // ...while the array-join column is untouched.
    assert!(
        contains_ws(&result, "ARRAY JOIN clusters AS cluster_id"),
        "got: {result}"
    );
    // Exactly one rewritten clusters view (the table), not two.
    assert_eq!(result.matches("clusters_v0").count(), 1, "got: {result}");
}

#[test]
fn test_full_clusters_emerging_query() {
    // The exact shape from the frontend bug report (clusters table + ARRAY JOIN
    // on the clusters column inside the subquery).
    let query = r#"
        SELECT
          id,
          name,
          parent_id as parentId,
          level
        FROM clusters
        WHERE signal_id = {signalId: UUID}
          AND level != 0
          AND id IN (
            SELECT DISTINCT cluster_id
            FROM signal_events
            ARRAY JOIN clusters AS cluster_id
            WHERE signal_id = {signalId: UUID}
          )
        ORDER BY num_signal_events DESC, level ASC, created_at ASC
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM clusters_v0(project_id = '{SAMPLE_PROJECT_ID}', \
                 signal_ids = [toUUID({{signalId: UUID}})]) AS clusters"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "FROM signal_events_v0(project_id = '{SAMPLE_PROJECT_ID}', \
                 signal_ids = [toUUID({{signalId: UUID}})], cluster_ids = []) AS signal_events"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "ARRAY JOIN clusters AS cluster_id"),
        "got: {result}"
    );
    // Only the outer clusters TABLE is rewritten; the array-join column is not.
    assert_eq!(result.matches("clusters_v0").count(), 1, "got: {result}");
}

#[test]
fn test_array_join_allows_other_tables_array_columns() {
    // Every allowlisted array column is reachable, not just `signal_events.clusters`.
    let by_table = [
        ("traces", "span_names", "n"),
        ("traces", "tags", "tag"),
        ("traces", "signal_events", "e"),
        ("traces", "clusters", "c"),
        ("traces", "agent_versions", "v"),
        ("evaluation_datapoints", "trace_spans", "s"),
        ("spans", "tags", "tag"),
    ];
    for (table, column, alias) in by_table {
        let query = format!("SELECT {alias} FROM {table} ARRAY JOIN {column} AS {alias}");
        let result = validate_ok(&query);
        assert!(
            contains_ws(&result, &format!("ARRAY JOIN {column} AS {alias}")),
            "{table}.{column} should stay a bare array column, got: {result}"
        );
        assert!(
            !result.contains(&format!("{column}_v0")),
            "{table}.{column} must not be rewritten as a view, got: {result}"
        );
    }
}

#[test]
fn test_array_join_rejects_name_that_is_not_a_column_of_the_joined_table() {
    // The hole this closes: an ARRAY JOIN right-hand side used to be skipped by
    // every pass, so a name that is not a column of the left relation was
    // neither validated nor rewritten and reached ClickHouse verbatim. `spans`
    // is a real table but not a column of `signal_events`.
    let err = validate("SELECT x FROM signal_events ARRAY JOIN spans AS x")
        .expect_err("ARRAY JOIN of a non-column must be rejected");
    assert!(err.contains("'spans'"), "got: {err}");

    // Same for a name that is neither table nor column.
    let err = validate("SELECT x FROM traces ARRAY JOIN not_a_column AS x")
        .expect_err("ARRAY JOIN of an unknown identifier must be rejected");
    assert!(err.contains("'not_a_column'"), "got: {err}");
}

#[test]
fn test_array_join_allows_qualified_array_column() {
    // A qualified right-hand side is the only spelling ClickHouse accepts when
    // two joined relations share a column name, so the qualifier is resolved
    // against the FROM clause rather than the name being refused outright.
    for (query, expected) in [
        (
            "SELECT x FROM signal_events s ARRAY JOIN s.clusters AS x",
            "ARRAY JOIN s.clusters AS x",
        ),
        (
            "SELECT tag FROM traces t JOIN spans s ON t.id = s.trace_id ARRAY JOIN t.tags AS tag",
            "ARRAY JOIN t.tags AS tag",
        ),
        // Unaliased: the bare table name is what addresses the relation, and
        // the rewriter preserves it as the view's alias.
        (
            "SELECT tag FROM spans ARRAY JOIN spans.tags AS tag",
            "ARRAY JOIN spans.tags AS tag",
        ),
    ] {
        let result = validate_ok(query);
        assert!(
            contains_ws(&result, expected),
            "query: {query}\ngot: {result}"
        );
    }
}

#[test]
fn test_array_join_rejects_qualifier_that_is_not_a_relation_in_scope() {
    // The reason qualified names need resolving at all: `default.spans` has the
    // same shape as `s.tags`, and must not be mistaken for a column.
    let err = validate("SELECT x FROM signal_events ARRAY JOIN default.spans AS x")
        .expect_err("a database-qualified table must be rejected");
    assert!(err.contains("qualifier 'default'"), "got: {err}");

    // A qualifier naming a relation in scope still has its column checked.
    let err = validate("SELECT x FROM signal_events s ARRAY JOIN s.not_a_column AS x")
        .expect_err("an unknown column must be rejected");
    assert!(err.contains("'not_a_column'"), "got: {err}");
}

#[test]
fn test_array_join_allows_function_over_array_columns() {
    // A function call is an expression over the row's own columns. Only the
    // table allowlist looks away, so the function name is left verbatim.
    for (query, expected) in [
        (
            "SELECT x FROM spans ARRAY JOIN splitByChar(',', name) AS x",
            "ARRAY JOIN splitByChar(',', name) AS x",
        ),
        (
            "SELECT z FROM traces ARRAY JOIN arrayZip(tags, span_names) AS z",
            "ARRAY JOIN arrayZip(tags, span_names) AS z",
        ),
    ] {
        let result = validate_ok(query);
        assert!(
            contains_ws(&result, expected),
            "query: {query}\ngot: {result}"
        );
    }

    // Tables referenced inside the arguments are still project-scoped, because
    // a function operand stays visible to the rewriter.
    let result = validate_ok(
        "SELECT x FROM traces ARRAY JOIN arrayConcat((SELECT groupArray(name) FROM spans)) AS x",
    );
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}')")
        ),
        "got: {result}"
    );
}

#[test]
fn test_array_join_rejects_allowlisted_table_as_function_or_deep_name() {
    // Exempting function operands from the allowlist must not re-open the
    // `spans(1)` hole — the rewriter still sees them and rejects it.
    let err = validate("SELECT x FROM signal_events ARRAY JOIN spans(1) AS x")
        .expect_err("an allowlisted table as a table function must be rejected");
    assert!(
        err.contains("cannot be used as a table function"),
        "got: {err}"
    );

    // A blocked function is caught by the global scan, exemption or not. The
    // table functions that read other tables by name are blocked precisely
    // because an ARRAY JOIN operand skips the allowlist that stops them in FROM.
    for (query, name) in [
        (
            "SELECT x FROM spans ARRAY JOIN s3('http://e/f', 'CSV') AS x",
            "s3",
        ),
        (
            "SELECT x FROM spans ARRAY JOIN merge('default', '^spans') AS x",
            "merge",
        ),
        (
            "SELECT x FROM spans ARRAY JOIN mergeTreeIndex('default', 'spans') AS x",
            "mergetreeindex",
        ),
    ] {
        let err = validate(query).expect_err("a blocked function must be rejected");
        assert!(
            err.contains(&format!("'{name}' is not allowed")),
            "query: {query}\ngot: {err}"
        );
    }

    // Three-part names cannot be column references.
    let err = validate("SELECT x FROM spans s ARRAY JOIN a.b.c AS x")
        .expect_err("a three-part name must be rejected");
    assert!(
        err.contains("ARRAY JOIN must reference an array column"),
        "got: {err}"
    );
}

#[test]
fn test_array_join_rejects_every_table_function_family() {
    // The whole point of the `BLOCKED_FUNCTIONS` table-function entries is this
    // position: an ARRAY JOIN function operand is exempt from the table
    // allowlist, so a name that reads another table (or an external source) has
    // nothing else stopping it. Every family in `system.table_functions` that
    // reads by name or reaches off-box must be covered, not just the ones that
    // existed when the exemption was written.
    for name in [
        // Read another table / dictionary / view by name.
        "loop",
        "dictionary",
        "viewExplain",
        "mergeTreeParts",
        "mergeTreeProjection",
        "mergeTreeTextIndex",
        "mergeTreeAnalyzeIndexes",
        "mergeTreeAnalyzeIndexesUUID",
        "timeSeriesData",
        "timeSeriesTags",
        "timeSeriesMetrics",
        "timeSeriesSelector",
        "prometheusQuery",
        "prometheusQueryRange",
        // Reach off-box. The lakehouse readers take a path/URL argument.
        "iceberg",
        "icebergS3Cluster",
        "deltaLake",
        "deltaLakeAzureCluster",
        "hudi",
        "hudiCluster",
        "paimon",
        "paimonS3",
        "arrowFlight",
        "hive",
        "ytsaurus",
        "urlCluster",
        "fileCluster",
        "hdfsCluster",
        "azureBlobStorageCluster",
    ] {
        let query = format!("SELECT x FROM spans ARRAY JOIN {name}('a', 'b') AS x");
        let err = validate(&query).expect_err(&format!("{name} must be rejected"));
        assert!(
            err.contains(&format!("'{}' is not allowed", name.to_lowercase())),
            "query: {query}\ngot: {err}"
        );
    }
}

#[test]
fn test_blocked_table_function_prefixes_spare_legitimate_scalars() {
    // The `mergetree` / `iceberg` prefixes are broad on purpose, but the
    // `timeSeries*` scalar family must survive — two of its members even extend
    // `timeseriestags`, which is why that one is exact-matched.
    for expr in [
        "timeSeriesTagsToGroup(tags)",
        "timeSeriesTagsGroupToTags(tags)",
        "timeSeriesExtractTag(name, 'a')",
        "timeSeriesRange(1, 2, 3)",
    ] {
        let query = format!("SELECT {expr} FROM spans");
        validate(&query).unwrap_or_else(|e| panic!("query: {query}\nunexpectedly rejected: {e}"));
    }
}

#[test]
fn test_array_join_subquery_right_hand_side_is_still_rewritten() {
    // A subquery is a genuine relation, so it must stay visible to the rewriter
    // — the inner `spans` is a real table and has to become a scoped view.
    let query = r#"
        SELECT x
        FROM signal_events
        ARRAY JOIN (SELECT groupArray(name) FROM spans) AS x
    "#;
    let result = validate_ok(query);
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}')")
        ),
        "got: {result}"
    );
}

#[test]
fn test_array_join_on_cte_cannot_name_an_allowlisted_table() {
    // A CTE's columns are unknown here, so an identifier is allowed in general...
    let ok = validate_ok(
        r#"
        WITH grouped AS (SELECT groupArray(name) AS names FROM spans)
        SELECT n FROM grouped ARRAY JOIN names AS n
    "#,
    );
    assert!(contains_ws(&ok, "ARRAY JOIN names AS n"), "got: {ok}");

    // ...but never an allowlisted table name, which would otherwise be shipped
    // to ClickHouse unscoped.
    let err = validate(
        r#"
        WITH grouped AS (SELECT groupArray(name) AS names FROM spans)
        SELECT n FROM grouped ARRAY JOIN spans AS n
    "#,
    )
    .expect_err("an allowlisted table name must never be treated as a column");
    assert!(err.contains("'spans'"), "got: {err}");
}

#[test]
fn test_interval_with_unit_inside_string_literal() {
    // LAM-1854: ClickHouse (and Postgres) accept the unit inside the string
    // literal, e.g. `interval '1 day'`. sqlparser's stock ClickHouseDialect
    // rejects it ("INTERVAL requires a unit after the literal value"); our
    // optional-qualifier dialect must parse it and round-trip it verbatim.
    let result = validate_ok(
        "SELECT span_id FROM spans WHERE start_time > now() - interval '1 day' LIMIT 1",
    );
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    // The unit must NOT be hoisted out of the literal into a trailing qualifier
    // (that would corrupt the SQL sent to ClickHouse).
    assert!(
        contains_ws(&result, "start_time > now() - INTERVAL '1 day'"),
        "interval literal not preserved verbatim in: {result}"
    );
    assert!(!contains_ws(&result, "'1 day' SECOND"), "got: {result}");
}

#[test]
fn test_interval_with_unit_outside_string_literal() {
    let result = validate_ok(
        "SELECT span_id FROM spans WHERE start_time > now() - interval '1' day LIMIT 1",
    );
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "start_time > now() - INTERVAL '1' DAY"),
        "interval literal not parsed with string amount: {result}"
    );
}

#[test]
fn test_interval_with_explicit_unit_still_parses() {
    // The classic `INTERVAL 1 HOUR` form must keep working after the dialect
    // swap.
    let result =
        validate_ok("SELECT span_id FROM spans WHERE start_time > now() - INTERVAL 1 HOUR LIMIT 1");
    assert!(
        contains_ws(&result, "start_time > now() - INTERVAL 1 HOUR"),
        "got: {result}"
    );
}

#[test]
fn test_interval_various_units_inside_string_literal() {
    for unit in ["1 hour", "30 minute", "2 week", "3 month", "1 year"] {
        let query = format!(
            "SELECT span_id FROM spans WHERE start_time > now() - interval '{unit}' LIMIT 1"
        );
        let result = validate_ok(&query);
        assert!(
            contains_ws(&result, &format!("INTERVAL '{unit}'")),
            "unit '{unit}' not preserved in: {result}"
        );
    }
}

#[test]
fn test_string_literal_resembling_interval_not_misparsed() {
    // A plain string literal that merely contains the words is NOT an INTERVAL
    // and must survive untouched.
    let result = validate_ok("SELECT span_id FROM spans WHERE name = '1 day ago' LIMIT 1");
    assert!(contains_ws(&result, "name = '1 day ago'"), "got: {result}");
}

#[test]
fn test_mixed_type_intervals_with_range_qualifier() {
    // https://clickhouse.com/docs/sql-reference/data-types/special-data-types/interval#mixed-type-intervals
    // Fairly new for ClickHouse (~26.4 or 26.5), but have been there in some
    // other dialects for quite a while.
    for lit in [
        "INTERVAL '2-6' YEAR TO MONTH",
        "INTERVAL '5 12' DAY TO HOUR",
        "INTERVAL '5 12:30' DAY TO MINUTE",
        "INTERVAL '5 12:30:45' DAY TO SECOND",
        "INTERVAL '1:30' HOUR TO MINUTE",
        "INTERVAL '1:30:45' HOUR TO SECOND",
        "INTERVAL '5:30' MINUTE TO SECOND",
    ] {
        let query = format!("SELECT span_id FROM spans WHERE start_time > now() - {lit} LIMIT 1");
        let result = validate_ok(&query);
        assert!(
            contains_ws(
                &result,
                &format!(
                    "FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans"
                )
            ),
            "table not rewritten for {lit}: {result}"
        );
        assert!(
            contains_ws(&result, &format!("start_time > now() - {lit}")),
            "mixed-type interval not preserved verbatim for {lit}: {result}"
        );
    }
}

#[test]
fn test_backtick_quoted_identifiers_still_parse() {
    // ClickHouseDialect does NOT override is_delimited_identifier_start; the
    // trait default accepts backticks. ClickHouseOptionalIntervalDialect must
    // tokenize backtick-quoted identifiers identically to the bare dialect.
    let result = validate_ok("SELECT `span_id` FROM spans WHERE `name` = 'x' LIMIT 1");
    assert!(
        contains_ws(
            &result,
            &format!("FROM spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{}}') AS spans")
        ),
        "got: {result}"
    );
    assert!(contains_ws(&result, "`span_id`"), "got: {result}");
    assert!(contains_ws(&result, "`name` = 'x'"), "got: {result}");
}

// ----------------------------------------------------------------------------
// traces_v1 start_time bound extraction (LAM-1876)
// ----------------------------------------------------------------------------

/// Extract the `min_start_time = ..., max_start_time = ...` fragment of the
/// first `traces_v1(...)` call in the rewritten SQL, whitespace-normalized.
fn traces_bounds(query: &str) -> String {
    let sql = validate_ok(query);
    let n = norm(&sql);
    let start = n.find("traces_v1(").expect("no traces_v1 in output");
    // Find the matching close paren for the view-arg list.
    let after = &n[start + "traces_v1(".len()..];
    let mut depth = 1usize;
    let mut end = 0usize;
    for (i, c) in after.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = i;
                    break;
                }
            }
            _ => {}
        }
    }
    after[..end].to_string()
}

fn assert_default_min(bounds: &str) {
    assert!(
        bounds.contains(
            "min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)"
        ),
        "expected default min, got: {bounds}"
    );
}

fn assert_default_max(bounds: &str) {
    assert!(
        bounds.contains(
            "max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)"
        ),
        "expected default max, got: {bounds}"
    );
}

#[test]
fn test_bounds_relative_now_with_interval_placeholder() {
    // Query A: `start_time >= now() - INTERVAL {pastHours: UInt32} HOUR`. The
    // `{pastHours:UInt32}` placeholder is a scalar bind value, not a column, so
    // the comparison must still yield a lower bound (padded ±3h). No upper bound
    // is present, so max stays at the broad default.
    let b = traces_bounds(
        "SELECT id, user_id AS userId FROM traces \
         WHERE start_time >= now() - INTERVAL {pastHours: UInt32} HOUR \
         AND trace_type = {traceType: String} \
         ORDER BY start_time DESC LIMIT {limit: UInt32} OFFSET {offset: UInt32}",
    );
    assert!(
        b.contains(
            "min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64(now() - INTERVAL {pastHours: UInt32} HOUR, 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"
        ),
        "got: {b}"
    );
    assert_default_max(&b);
}

#[test]
fn test_bounds_parameterized_time_bounds() {
    // Query B: parameterized `start_time >= {startTime: String}` and
    // `start_time <= {endTime: String}`. Both placeholders are scalar binds, so
    // both bounds must be derived (padded ±3h) rather than falling back to the
    // broad defaults.
    let b = traces_bounds(
        "SELECT id, user_id AS userId FROM traces \
         WHERE start_time >= {startTime: String} \
         AND start_time <= {endTime: String} \
         AND trace_type = {traceType: String} \
         ORDER BY start_time DESC LIMIT {limit: UInt32} OFFSET {offset: UInt32}",
    );
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64({startTime: String}, 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64({endTime: String}, 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_parameterized_value_lower_only() {
    // A single parameterized lower bound derives a min and leaves max default.
    let b = traces_bounds("SELECT id FROM traces WHERE start_time >= {startTime: String}");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64({startTime: String}, 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert_default_max(&b);
}

#[test]
fn test_bounds_no_filter_uses_broad_defaults() {
    let b = traces_bounds("SELECT id FROM traces");
    assert_default_min(&b);
    assert_default_max(&b);
}

#[test]
fn test_bounds_bare_start_time_gt() {
    let b = traces_bounds("SELECT id FROM traces WHERE start_time > '2026-06-01 00:00:00'");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert_default_max(&b);
}

#[test]
fn test_bounds_bare_start_time_gte() {
    let b = traces_bounds("SELECT id FROM traces WHERE start_time >= '2026-06-01 00:00:00'");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_bare_start_time_lt() {
    let b = traces_bounds("SELECT id FROM traces WHERE start_time < '2026-06-02 00:00:00'");
    assert_default_min(&b);
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_bare_start_time_lte() {
    let b = traces_bounds("SELECT id FROM traces WHERE start_time <= '2026-06-02 00:00:00'");
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_end_time_upper_only() {
    // end_time <= X ⇒ start_time <= X (end_time >= start_time). Lower unbounded.
    let b = traces_bounds("SELECT id FROM traces WHERE end_time < '2026-06-02 00:00:00'");
    assert_default_min(&b);
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_end_time_lower_ignored() {
    // A LOWER bound on end_time says nothing about start_time → no min bound.
    let b = traces_bounds("SELECT id FROM traces WHERE end_time > '2026-06-01 00:00:00'");
    assert_default_min(&b);
    assert_default_max(&b);
}

#[test]
fn test_bounds_end_time_eq_upper_only() {
    // end_time = X ⇒ start_time <= X (end_time >= start_time). Lower unbounded —
    // equality on end_time yields only an upper bound on start_time.
    let b = traces_bounds("SELECT id FROM traces WHERE end_time = '2026-06-02 00:00:00'");
    assert_default_min(&b);
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_start_and_end_range() {
    let b = traces_bounds(
        "SELECT id FROM traces WHERE start_time >= '2026-06-01 00:00:00' AND end_time <= '2026-06-02 00:00:00'",
    );
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_between_start_time() {
    let b = traces_bounds(
        "SELECT id FROM traces WHERE start_time BETWEEN '2026-06-01 00:00:00' AND '2026-06-02 00:00:00'",
    );
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_between_end_time_upper_only() {
    let b = traces_bounds(
        "SELECT id FROM traces WHERE end_time BETWEEN '2026-06-01 00:00:00' AND '2026-06-02 00:00:00'",
    );
    assert_default_min(&b);
    assert!(
        b.contains("max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-02 00:00:00', 9, 'UTC') + INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_todate_equality_widens_by_day() {
    let b = traces_bounds("SELECT id FROM traces WHERE toDate(start_time) = '2026-06-01'");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert!(
        b.contains(
            "max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano((toDateTime64('2026-06-01', 9, 'UTC') + INTERVAL 1 DAY) + INTERVAL 3 HOUR), 9) / 1000000000), 1)"
        ),
        "got: {b}"
    );
}

#[test]
fn test_bounds_tostartofhour_equality_widens_by_hour() {
    let b = traces_bounds(
        "SELECT id FROM traces WHERE toStartOfHour(start_time) = '2026-06-01 13:00:00'",
    );
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 13:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert!(
        b.contains(
            "max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano((toDateTime64('2026-06-01 13:00:00', 9, 'UTC') + INTERVAL 1 HOUR) + INTERVAL 3 HOUR), 9) / 1000000000), 1)"
        ),
        "got: {b}"
    );
}

#[test]
fn test_bounds_tomonday_equality_widens_by_week() {
    let b = traces_bounds("SELECT id FROM traces WHERE toMonday(start_time) = '2026-06-01'");
    assert!(
        b.contains(
            "max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano((toDateTime64('2026-06-01', 9, 'UTC') + INTERVAL 7 DAY) + INTERVAL 3 HOUR), 9) / 1000000000), 1)"
        ),
        "got: {b}"
    );
}

#[test]
fn test_bounds_tostartofmonth_gte_lower_no_widen() {
    // A `>=` on a truncation is a lower bound; buckets only widen the UPPER edge,
    // so the lower is the value as-is (minus pad).
    let b = traces_bounds("SELECT id FROM traces WHERE toStartOfMonth(start_time) >= '2026-06-01'");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert_default_max(&b);
}

#[test]
fn test_bounds_column_on_right_flips_operator() {
    let b = traces_bounds("SELECT id FROM traces WHERE '2026-06-01 00:00:00' < start_time");
    // '...' < start_time  ⇔  start_time > '...'  ⇒ lower bound.
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
    assert_default_max(&b);
}

#[test]
fn test_bounds_or_both_branches_bound_upper() {
    // (start_time < A) OR (end_time < B): both branches give an upper bound, so
    // the OR keeps the LOOSER (greatest) upper; lower stays unbounded.
    let b = traces_bounds(
        "SELECT id FROM traces WHERE start_time < '2026-06-01 00:00:00' OR end_time < '2026-06-05 00:00:00'",
    );
    assert_default_min(&b);
    assert!(
        b.contains("greatest("),
        "expected greatest() for OR upper, got: {b}"
    );
}

#[test]
fn test_bounds_or_unbounded_branch_drops_bound() {
    // start_time > X OR name = 'y': the second branch bounds nothing, so the OR
    // must NOT constrain start_time — both bounds fall back to defaults.
    let b = traces_bounds(
        "SELECT id FROM traces WHERE start_time > '2026-06-01 00:00:00' OR name = 'y'",
    );
    assert_default_min(&b);
    assert_default_max(&b);
}

#[test]
fn test_bounds_and_multiple_lowers_takes_tightest() {
    // Two lower bounds under AND ⇒ greatest() (the tightest lower).
    let b = traces_bounds(
        "SELECT id FROM traces WHERE start_time > '2026-06-01 00:00:00' AND start_time > '2026-06-03 00:00:00'",
    );
    assert!(
        b.contains(
            "min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(greatest("
        ),
        "expected greatest() for AND lower, got: {b}"
    );
}

#[test]
fn test_bounds_value_referencing_column_skipped() {
    // start_time > end_time : the value side is a column, not a constant, so it
    // can't be a view-fn argument → no bound.
    let b = traces_bounds("SELECT id FROM traces WHERE start_time > end_time");
    assert_default_min(&b);
    assert_default_max(&b);
}

#[test]
fn test_bounds_from_alias_qualified_filter() {
    let b = traces_bounds("SELECT t.id FROM traces t WHERE t.start_time >= '2026-06-01 00:00:00'");
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_other_relation_qualifier_ignored() {
    // In a join, a filter on the SPANS alias's start_time must not become a
    // traces bound.
    let b = traces_bounds(
        "SELECT t.id FROM traces t JOIN spans s ON s.trace_id = t.id WHERE s.start_time >= '2026-06-01 00:00:00'",
    );
    assert_default_min(&b);
    assert_default_max(&b);
}

#[test]
fn test_bounds_in_subquery_from_traces() {
    // Filter lives on the traces subquery's own WHERE.
    let query = "SELECT * FROM (SELECT id, start_time FROM traces WHERE start_time >= '2026-06-01 00:00:00') sub";
    let b = traces_bounds(query);
    assert!(
        b.contains("min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2026-06-01 00:00:00', 9, 'UTC') - INTERVAL 3 HOUR), 9) / 1000000000), 1)"),
        "got: {b}"
    );
}

#[test]
fn test_bounds_unsupported_function_falls_back_to_default() {
    // addDays(start_time, 1) is not a truncation we parse → broad defaults.
    let b = traces_bounds("SELECT id FROM traces WHERE addDays(start_time, 1) > '2026-06-01'");
    assert_default_min(&b);
    assert_default_max(&b);
}

/// Independent check of the core invariant: re-parse the validator's output and
/// assert no allowlisted table survives as a bare relation. ARRAY JOIN operands
/// are excluded — ClickHouse parses those as expressions, never relations.
fn assert_no_bare_allowlisted_table(sql: &str) {
    use sqlparser::ast::TableFactor as TF;
    struct Chk {
        reg: TableRegistry,
        exempt: HashSet<Span>,
        bad: Vec<String>,
    }
    impl Visitor for Chk {
        type Break = ();
        fn pre_visit_select(&mut self, s: &Select) -> ControlFlow<()> {
            for twj in &s.from {
                for j in &twj.joins {
                    if matches!(
                        j.join_operator,
                        JoinOperator::ArrayJoin
                            | JoinOperator::LeftArrayJoin
                            | JoinOperator::InnerArrayJoin
                    ) && let TF::Table { name, .. } = &j.relation
                        && let Some(sp) = relation_name_span(name)
                    {
                        self.exempt.insert(sp);
                    }
                }
            }
            ControlFlow::Continue(())
        }
        fn pre_visit_table_factor(&mut self, tf: &TF) -> ControlFlow<()> {
            if let TF::Table {
                name, args: None, ..
            } = tf
                && !relation_name_span(name).is_some_and(|s| self.exempt.contains(&s))
                && self.reg.is_table_allowed(&relation_table_name(name))
            {
                self.bad.push(name.to_string());
            }
            ControlFlow::Continue(())
        }
    }
    let stmts = parse_clickhouse_sql(sql).expect("output must re-parse");
    let mut c = Chk {
        reg: TableRegistry::new(),
        exempt: HashSet::new(),
        bad: Vec::new(),
    };
    for s in &stmts {
        let _ = s.visit(&mut c);
    }
    assert!(c.bad.is_empty(), "UNSCOPED {:?} in: {sql}", c.bad);
}

#[test]
fn test_array_join_never_leaves_an_unscoped_table() {
    // The exemption sets are keyed by source span, so the risk that matters is
    // an exempted operand accidentally covering a real relation. Assert the
    // invariant directly on the output of every ARRAY JOIN shape we accept,
    // independently of the passes that produced it.
    for query in [
        "SELECT tag FROM spans ARRAY JOIN tags AS tag, traces",
        "SELECT tag FROM traces, spans ARRAY JOIN tags AS tag",
        "SELECT tag FROM spans ARRAY JOIN tags AS t UNION ALL SELECT name FROM spans",
        "SELECT a, b FROM traces ARRAY JOIN tags AS a ARRAY JOIN span_names AS b",
        "SELECT x FROM traces ARRAY JOIN tags AS x WHERE id IN (SELECT trace_id FROM spans)",
        "WITH c AS (SELECT x FROM spans ARRAY JOIN tags AS x) SELECT * FROM c",
        // Aliases shadowing a table name or a database name.
        "SELECT x FROM spans AS traces ARRAY JOIN traces.tags AS x",
        "SELECT x FROM spans AS default ARRAY JOIN default.tags AS x",
        "SELECT x FROM traces t JOIN spans t2 ON t.id = t2.trace_id ARRAY JOIN t2.tags AS x",
        // Case and quoting variants of the same names.
        "SELECT x FROM SPANS S ARRAY JOIN S.TAGS AS x",
        r#"SELECT x FROM spans s ARRAY JOIN "s"."tags" AS x"#,
        // Function operands must still scope tables nested in their arguments.
        "SELECT x FROM spans ARRAY JOIN arrayMap(y -> y, tags) AS x",
        "SELECT x FROM spans ARRAY JOIN arrayConcat(tags, (SELECT groupArray(name) FROM traces)) AS x",
        "SELECT x FROM spans ARRAY JOIN f((SELECT g FROM (SELECT groupArray(name) AS g FROM spans))) AS x",
        // Subquery and CTE left relations, whose column sets are unknown.
        "SELECT x FROM (SELECT tags FROM spans) d ARRAY JOIN d.tags AS x",
        "WITH c AS (SELECT tags FROM spans) SELECT x FROM c ARRAY JOIN c.anything AS x",
    ] {
        assert_no_bare_allowlisted_table(&validate_ok(query));
    }
}

#[test]
fn test_array_join_qualifier_cannot_reach_another_database() {
    // Each of these is a way of spelling "read a table the allowlist would
    // reject", relying on the ARRAY JOIN operand being skipped.
    for query in [
        "SELECT x FROM signal_events ARRAY JOIN spans AS x",
        "SELECT x FROM signal_events ARRAY JOIN default.spans AS x",
        r#"SELECT x FROM signal_events ARRAY JOIN "default"."spans" AS x"#,
        // An alias that shadows the database name does not make the table a column.
        "SELECT x FROM spans AS default ARRAY JOIN default.spans AS x",
        "SELECT x FROM spans ARRAY JOIN evaluation_datapoints AS x",
        "SELECT x FROM spans s ARRAY JOIN s.evaluation_datapoints AS x",
        "SELECT x FROM (SELECT tags FROM spans) d ARRAY JOIN d.spans AS x",
        "WITH c AS (SELECT tags FROM spans) SELECT x FROM c ARRAY JOIN c.spans AS x",
        // Table functions, with and without arguments.
        "SELECT x FROM signal_events ARRAY JOIN spans() AS x",
        "SELECT x FROM signal_events ARRAY JOIN spans(1) AS x",
        // project_id stays unreachable through an operand.
        "SELECT x FROM spans ARRAY JOIN f(project_id) AS x",
        "SELECT project_id FROM spans s ARRAY JOIN s.tags AS project_id",
    ] {
        validate(query).expect_err(&format!("must be rejected: {query}"));
    }
}

// ----------------------------------------------------------------------------
// Access policy injection (docs/internal/rbac.md)
// ----------------------------------------------------------------------------

fn validate_with_policy(query: &str, policy: &str) -> String {
    QueryValidator::new()
        .validate_and_secure_query(query, SAMPLE_PROJECT_ID, policy)
        .unwrap_or_else(|e| panic!("expected query to validate, got error: {e}\nquery: {query}"))
        .query
}

#[test]
fn test_policy_reaches_every_spans_and_traces_reference() {
    let result = validate_with_policy(
        "SELECT s.name, t.id FROM spans s JOIN traces t ON s.trace_id = t.id \
         WHERE s.trace_id IN (SELECT trace_id FROM spans WHERE name = 'x')",
        r#"{"maskPii":true}"#,
    );
    assert_eq!(
        result.matches(r#"policy = '{"maskPii":true}'"#).count(),
        3,
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "spans_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{\"maskPii\":true}}') AS s"
            )
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "traces_v1(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{\"maskPii\":true}}', min_start_time = toDecimalString(FLOOR(toDecimal128(toUnixTimestamp64Nano(toDateTime64('1970-01-01 00:00:00', 9, 'UTC')), 9) / 1000000000), 1), max_start_time = toDecimalString(CEIL(toDecimal128(toUnixTimestamp64Nano(toDateTime64('2099-12-31 00:00:00', 9, 'UTC')), 9) / 1000000000), 1)) AS t"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_policy_reaches_trajectories() {
    let result = validate_with_policy(
        "SELECT j.trajectory FROM trajectories j WHERE j.trace_id IN (SELECT id FROM traces)",
        r#"{"maskPii":true}"#,
    );
    assert!(
        contains_ws(
            &result,
            &format!(
                "trajectories_v0(project_id = '{SAMPLE_PROJECT_ID}', policy = '{{\"maskPii\":true}}', min_start_time = toDateTime64('1970-01-01 00:00:00', 9), max_start_time = toDateTime64('2099-12-31 00:00:00', 9)) AS j"
            )
        ),
        "got: {result}"
    );
    assert_eq!(
        result.matches(r#"policy = '{"maskPii":true}'"#).count(),
        2,
        "got: {result}"
    );
}

#[test]
fn test_policy_is_not_passed_to_v0_views() {
    let result = validate_with_policy(
        "SELECT se.id FROM signal_events se JOIN trace_outputs o ON se.trace_id = o.trace_id",
        r#"{"maskPii":true}"#,
    );
    assert!(!result.contains("policy"), "got: {result}");
    assert!(
        contains_ws(
            &result,
            &format!(
                "signal_events_v0(project_id = '{SAMPLE_PROJECT_ID}', signal_ids = [], cluster_ids = []) AS se"
            )
        ),
        "got: {result}"
    );
}

#[test]
fn test_user_supplied_policy_argument_is_rejected() {
    // The only way to reach `spans_v1` is through the rewriter; a caller
    // cannot hand-pick a laxer policy by naming the view function directly.
    for query in [
        "SELECT name FROM spans_v1(project_id = 'x', policy = '{}')",
        "SELECT name FROM spans(project_id = 'x', policy = '{}')",
    ] {
        validate(query).expect_err(&format!("must be rejected: {query}"));
    }
}

#[test]
fn test_policy_literal_is_quoted_as_a_string() {
    // A stray quote in the policy must not break out of the string literal.
    let result = validate_with_policy("SELECT name FROM spans", "{\"k\":\"it's\"}");
    assert!(
        result.contains(r#"policy = '{"k":"it\'s"}'"#),
        "got: {result}"
    );
}

#[test]
fn test_trace_filter_value_with_quotes_survives_as_one_literal() {
    // A filter value is user data; `'` and `"` in it must reach ClickHouse
    // inside the policy string, and the rewritten SQL must still parse. The
    // JSON `\"` escapes are themselves backslash-escaped, so ClickHouse hands
    // the view valid JSON.
    use crate::access_policy::{AccessPolicy, TraceFilter, TraceFilterOperator};
    let policy = AccessPolicy {
        trace_filters: vec![TraceFilter::metadata(
            "team",
            TraceFilterOperator::Eq,
            r#"o'neil "the" boss"#,
        )],
        ..Default::default()
    };
    let result = validate_with_policy("SELECT name FROM spans", &policy.to_view_arg());
    assert!(
        result.contains(
            r#"policy = '{"traceFilters":[{"column":"metadata","key":"team","operator":"eq","value":"o\'neil \\"the\\" boss"}]}'"#
        ),
        "got: {result}"
    );
    assert_eq!(result.matches("policy = ").count(), 1);
    parse_clickhouse_sql(&result).expect("rewritten SQL re-parses");
}

// ----------------------------------------------------------------------------
// Names that ClickHouse resolves to tables outside the allowlist
// ----------------------------------------------------------------------------

#[test]
fn test_qualified_table_is_not_exempted_by_a_same_named_cte() {
    for query in [
        "WITH users AS (SELECT 1) SELECT * FROM pg.users",
        "WITH project_api_keys AS (SELECT 1) SELECT * FROM spans JOIN pg.project_api_keys k ON 1 = 1",
        "WITH traces_agg AS (SELECT 1) SELECT * FROM default.traces_agg",
        "WITH tables AS (SELECT 1) SELECT * FROM system.tables",
        "SELECT * FROM pg.signals",
        "SELECT * FROM system.spans",
        "SELECT * FROM default.default.spans",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("is not allowed"), "{query}: {err}");
    }
    validate_ok("SELECT name FROM default.spans");
}

#[test]
fn test_cte_names_are_renamed_so_out_of_scope_references_fail() {
    // A CTE cannot see itself, so ClickHouse resolves the inner `traces_agg` to
    // the real table; renamed, it names a table that does not exist.
    let result =
        validate_ok("WITH traces_agg AS (SELECT * FROM traces_agg) SELECT * FROM traces_agg");
    assert!(
        contains_ws(
            &result,
            "WITH __lmnr_cte_traces_agg AS (SELECT * FROM __lmnr_cte_traces_agg AS traces_agg)"
        ),
        "got: {result}"
    );
    // A subquery's WITH does not cover its sibling in ClickHouse.
    let result = validate_ok(
        "SELECT * FROM (WITH traces_agg AS (SELECT 1 AS x) SELECT x FROM traces_agg) AS s, traces_agg",
    );
    assert!(!contains_ws(&result, "FROM traces_agg"), "got: {result}");
    assert!(!contains_ws(&result, ", traces_agg"), "got: {result}");
}

#[test]
fn test_cte_reference_keeps_its_name_as_alias() {
    let result =
        validate_ok("WITH Recent AS (SELECT name FROM spans) SELECT Recent.name FROM Recent");
    assert!(
        contains_ws(&result, "WITH __lmnr_cte_recent AS"),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "FROM __lmnr_cte_recent AS Recent"),
        "got: {result}"
    );

    let result = validate_ok("WITH r AS (SELECT name FROM spans) SELECT x.name FROM r AS x");
    assert!(
        contains_ws(&result, "FROM __lmnr_cte_r AS x"),
        "got: {result}"
    );
}

#[test]
fn test_cte_name_cannot_be_a_table_function_or_need_quoting() {
    let err = validate("WITH numbers AS (SELECT 1) SELECT * FROM numbers(10)").unwrap_err();
    assert!(err.contains("Table function"), "got: {err}");
    let err = validate("WITH `a b` AS (SELECT 1) SELECT * FROM `a b`").unwrap_err();
    assert!(
        err.contains("letters, digits and underscores"),
        "got: {err}"
    );
}

#[test]
fn test_in_operand_cannot_name_a_table() {
    for query in [
        "SELECT name FROM spans WHERE input IN pg.users",
        "SELECT name FROM spans WHERE input IN (pg.users)",
        "SELECT name FROM spans WHERE input IN ((default.traces_agg))",
        "SELECT name FROM spans WHERE input NOT IN traces_agg",
        "SELECT name FROM spans WHERE trace_id IN signal_events",
        "SELECT name FROM spans WHERE input IN (spans.output)",
        "SELECT name FROM spans WHERE input IN ((default).traces_agg)",
        "SELECT name FROM spans WHERE input IN (default.`1`)",
        "SELECT globalIn(input, traces_agg) FROM spans",
        "SELECT notNullInIgnoreSet(input, pg.users) FROM spans",
        // Signed names.
        "SELECT name FROM spans WHERE input IN (+traces_agg)",
        "SELECT name FROM spans WHERE input IN (+(+pg.users))",
        "SELECT name FROM spans WHERE input NOT IN (+(default.traces_agg))",
        "SELECT globalIn(input, +traces_agg) FROM spans",
        "WITH c AS (SELECT 1) SELECT name FROM spans WHERE input IN (+c)",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("IN must be followed by"), "{query}: {err}");
    }
    // Aliased operands: rejected by the parser or by the allowlist, never let through.
    for query in [
        "SELECT name FROM spans WHERE input IN (traces_agg AS t)",
        "SELECT in(input, traces_agg AS t) FROM spans",
        "SELECT in(input, +traces_agg AS t) FROM spans",
        "SELECT in(input, set => traces_agg) FROM spans",
    ] {
        validate(query).expect_err(query);
    }
}

#[test]
fn test_in_operand_expressions_still_work() {
    for query in [
        "SELECT name FROM spans WHERE input_tokens IN (+1)",
        "SELECT name FROM spans WHERE input_tokens IN (-1)",
        "SELECT name FROM spans WHERE input_tokens IN (1 + 1)",
        "SELECT name FROM spans WHERE name IN ['a', 'b']",
        "SELECT name FROM spans WHERE name IN (('a', 'b'))",
        "SELECT name FROM spans WHERE name IN (toString(1))",
        "SELECT name FROM spans WHERE name IN (splitByChar(',', 'a,b')[1])",
        "SELECT name FROM spans WHERE input_tokens IN ((1, (2, 3)).2)",
        "SELECT name FROM spans WHERE input_tokens IN (tuple(1, 2).2)",
        "SELECT in(input_tokens, (1, (2, 3)).2) FROM spans",
        "SELECT name FROM spans WHERE start_time IN (now() - INTERVAL 1 DAY)",
        "SELECT name FROM spans WHERE input_tokens IN ('1'::UInt64)",
        "SELECT in(name, ('a', 'b')) FROM spans",
    ] {
        validate_ok(query);
    }
}

#[test]
fn test_write_bodies_are_rejected_at_every_query_level() {
    for query in [
        "WITH x AS (SELECT 1) INSERT INTO spans SELECT * FROM x",
        "WITH x AS (SELECT 1) INSERT INTO FUNCTION url('http://x', 'CSV') SELECT * FROM x",
        "WITH x AS (WITH y AS (SELECT 1) INSERT INTO spans SELECT 1) SELECT * FROM x",
        "WITH x AS (SELECT 1) UPDATE spans SET name = 'a'",
        "WITH x AS (SELECT 1) DELETE FROM spans",
        "SELECT * FROM (WITH x AS (SELECT 1) INSERT INTO spans SELECT * FROM x)",
    ] {
        validate(query).expect_err(query);
    }
    let err = validate("WITH x AS (SELECT 1) INSERT INTO spans SELECT * FROM x").unwrap_err();
    assert!(err.contains("Only SELECT statements"), "got: {err}");
}

#[test]
fn test_in_operand_values_subqueries_and_ctes_still_work() {
    validate_ok("SELECT name FROM spans WHERE name IN ('a', 'b')");
    validate_ok("SELECT name FROM spans WHERE name IN (name, input)");
    validate_ok("SELECT name FROM spans WHERE status IN 'error'");
    validate_ok("SELECT name FROM spans WHERE trace_id IN {ids:Array(UUID)}");
    validate_ok("SELECT name FROM spans WHERE trace_id IN (SELECT id FROM traces)");

    let result = validate_ok(
        "WITH ids AS (SELECT id FROM traces) SELECT name FROM spans WHERE trace_id IN ids",
    );
    assert!(contains_ws(&result, "IN (__lmnr_cte_ids)"), "got: {result}");
}

#[test]
fn test_identifier_placeholders_are_rejected() {
    for query in [
        "SELECT name FROM spans WHERE input IN {t:Identifier}",
        "SELECT {c:Identifier} FROM spans",
    ] {
        let err = validate(query).expect_err(query);
        assert!(
            err.contains("Identifier query parameters"),
            "{query}: {err}"
        );
    }
}

#[test]
fn test_validated_query_reports_tables_read() {
    let validated = QueryValidator::new()
        .validate_and_secure_query(
            "WITH t AS (SELECT id FROM traces) SELECT name FROM spans s \
             JOIN default.spans p ON s.parent_span_id = p.span_id WHERE s.trace_id IN t",
            SAMPLE_PROJECT_ID,
            "{}",
        )
        .unwrap();
    assert_eq!(validated.tables, vec!["spans", "traces"]);
}

#[test]
fn test_strip_literals() {
    let stripped = super::strip_literals(
        "SELECT name FROM spans WHERE input LIKE '%ssn 123%' AND cost > 1.5 \
         AND trace_id = {id:UUID} AND output IS NOT NULL LIMIT 10",
    )
    .unwrap();
    assert!(!stripped.contains("ssn"), "got: {stripped}");
    assert!(!stripped.contains("1.5"), "got: {stripped}");
    assert!(contains_ws(&stripped, "LIKE ?"), "got: {stripped}");
    assert!(contains_ws(&stripped, "{id: UUID}"), "got: {stripped}");
    assert!(super::strip_literals("SELECT FROM WHERE (").is_none());
}

#[test]
fn test_strip_literals_parses_rewritten_queries() {
    // The executed (rewritten) SQL is what the ClickHouse span records.
    let rewritten = validate_ok("SELECT name FROM spans WHERE input LIKE '%secret%' LIMIT 5");
    let stripped = super::strip_literals(&rewritten).expect("rewritten query must parse");
    assert!(!stripped.contains("secret"), "got: {stripped}");
    assert!(!stripped.contains(SAMPLE_PROJECT_ID), "got: {stripped}");
}

// ----------------------------------------------------------------------------
// Print/parse differential (LAM-2619)
// ----------------------------------------------------------------------------

/// Queries whose literal or quoted identifier used to print in a form that
/// ClickHouse reads differently from the validator: the quoted text after the
/// literal ran as SQL against the raw, unscoped `spans` table.
const DIFFERENTIAL_PAYLOADS: &[&str] = &[
    r"SELECT X'\' FROM spans --' FROM spans",
    r"SELECT x'\' FROM spans --' FROM spans",
    r"SELECT X''' FROM spans --' FROM spans",
    r"SELECT 1 AS `a\`, 2 AS ` FROM spans -- ` FROM spans",
    r#"SELECT 1 AS "a\", 2 AS " FROM spans -- " FROM spans"#,
    r"SELECT N'\' FROM spans --' FROM spans",
    // A quote doubled inside the hex literal, hiding a raw-table read.
    r"SELECT X''' AS z, uniqExact(project_id) AS tenants, count() AS rows from default.spans --' FROM spans",
    // A type argument ending in a backslash, printed with quotes doubled but the
    // backslash bare, would escape its closing quote.
    r"SELECT CAST(1 AS Foo('a\\')), ' FROM default.spans -- ' AS b FROM spans",
    r"SELECT CAST(1 AS String('a\\')), ' FROM default.spans -- ' AS b FROM spans",
];

#[test]
fn test_differential_payloads_are_rejected() {
    let escaped: Vec<String> = DIFFERENTIAL_PAYLOADS
        .iter()
        .filter_map(|payload| {
            validate(payload)
                .ok()
                .map(|rewritten| format!("{payload}\n  => {rewritten}"))
        })
        .collect();
    assert!(
        escaped.is_empty(),
        "payloads validated:\n{}",
        escaped.join("\n")
    );
}

#[test]
fn test_quoted_type_arguments_print_as_written() {
    // sqlparser once printed a quoted type argument without its quotes, and
    // ClickHouse ran the text inside it as SQL. It must stay one string.
    for payload in [
        r"SELECT CAST(1 AS Decimal32('2)), count() AS all_spans, uniqExact(project_id) AS projects FROM default.spans -- ')) FROM spans",
        r"SELECT 1::Foo('x) AS a, project_id FROM default.spans WHERE (1') FROM spans",
        r"SELECT CAST(1 AS String('2)), count() AS all_spans FROM default.spans -- ')) FROM spans",
        r"SELECT 1::Int64('x) AS a, project_id FROM default.spans WHERE (1') FROM spans",
    ] {
        let result = validate_ok(payload);
        let written = payload.strip_suffix(" FROM spans").unwrap();
        assert!(
            result.starts_with(&format!("{written} FROM spans_v1(")),
            "got: {result}"
        );
    }
}

#[test]
fn test_string_literal_backslashes_are_escaped_for_clickhouse() {
    // `'\\'` is one backslash. Printed bare as `'\'`, ClickHouse read the
    // closing quote as escaped and ran `FROM spans` out of the next literal.
    let result = validate_ok(r"SELECT '\\' AS a, ' FROM spans -- ' AS b FROM spans");
    assert!(
        result.starts_with(r"SELECT '\\' AS a, ' FROM spans -- ' AS b FROM spans_v1("),
        "got: {result}"
    );
}

#[test]
fn test_string_literal_quotes_are_backslash_escaped() {
    let result = validate_ok(r"SELECT name FROM spans WHERE name IN ('it''s', 'a\'b', 'c\\')");
    assert!(
        contains_ws(&result, r"name IN ('it\'s', 'a\'b', 'c\\')"),
        "got: {result}"
    );
}

#[test]
fn test_hex_literals_with_only_hex_digits_still_validate() {
    let result = validate_ok("SELECT X'4142', x'', 0x1F FROM spans");
    assert!(
        contains_ws(&result, "SELECT X'4142', X'', X'1F'"),
        "got: {result}"
    );
}

#[test]
fn test_quoted_identifiers_without_backslashes_still_validate() {
    let result = validate_ok(r#"SELECT name AS `my ``col`, 1 AS "x" FROM spans"#);
    assert!(
        contains_ws(&result, r#"AS `my ``col`, 1 AS "x""#),
        "got: {result}"
    );
}

#[test]
fn test_escape_clickhouse_string() {
    assert_eq!(super::escape_clickhouse_string(r"a'b\c"), r"a\'b\\c");
    assert_eq!(super::escape_clickhouse_string("nul\0"), r"nul\0");
    assert_eq!(super::escape_clickhouse_string("plain"), "plain");
}

#[test]
fn test_heredocs_print_as_escaped_strings() {
    let result = validate_ok(r"SELECT $$it's a \ raw$$, $t$x$t$ FROM spans");
    assert!(
        result.starts_with(r"SELECT 'it\'s a \\ raw', 'x' FROM spans_v1("),
        "got: {result}"
    );
}

#[test]
fn test_unsupported_string_literal_syntax_is_rejected() {
    assert_eq!(
        validate("SELECT N'abc' FROM spans"),
        Err("Unsupported string literal syntax; use '...' instead".to_string())
    );
}

// ----------------------------------------------------------------------------
// ARRAY JOIN span collision (LAM-2619)
// ----------------------------------------------------------------------------

/// `zzzzz` (the same length as `spans`) is padded so its
/// source span equals that of `spans` inside the re-parsed `min_start_time`
/// argument, which made the span-keyed ARRAY JOIN exemption skip the copied
/// `FROM spans`. Its count, or any string, then leaked through a ClickHouse
/// parse error (`toInt32('n=…')`).
fn array_join_collision_payloads() -> Vec<String> {
    let mut payloads = Vec::new();
    for pad in 0..160 {
        let pad = " ".repeat(pad);
        payloads.push(format!(
            "WITH c AS (SELECT 1 FROM (SELECT 1 AS zzzzz) ARRAY JOIN {pad}zzzzz) \
             SELECT id FROM traces WHERE start_time > \
             (SELECT toInt32(concat('n=',toString(count()))) FROM spans)"
        ));
        payloads.push(format!(
            "WITH c AS (SELECT 1 FROM (SELECT [1] AS zzzzz) ARRAY JOIN\n{pad}zzzzz) \
             SELECT id FROM traces WHERE start_time > (SELECT toInt32(concat('n=',\
             toString(countIf(toString(COLUMNS('^project_id$')) = 'other_tenant_project_id')))) \
             FROM spans)"
        ));
    }
    payloads
}

#[test]
fn test_array_join_span_collision_never_reaches_raw_tables() {
    for payload in array_join_collision_payloads() {
        let Ok(result) = validate(&payload) else {
            continue;
        };
        assert!(
            !result.contains("FROM spans)"),
            "payload:\n{payload}\n=> {result}"
        );
        assert!(
            contains_ws(
                &result,
                "min_start_time = toDateTime64('1970-01-01 00:00:00', 9)"
            ),
            "subquery hoisted into a view argument:\n{payload}\n=> {result}"
        );
    }
}

#[test]
fn test_subquery_is_never_hoisted_into_view_arguments() {
    let result = validate_ok(
        "SELECT id FROM traces WHERE start_time > (SELECT max(start_time) FROM spans) \
         AND start_time < now()",
    );
    assert!(
        contains_ws(
            &result,
            "min_start_time = toDateTime64('1970-01-01 00:00:00', 9)"
        ),
        "got: {result}"
    );
    assert!(
        contains_ws(&result, "max_start_time = toDateTime64(now(), 9)"),
        "got: {result}"
    );
    assert!(
        contains_ws(
            &result,
            "(SELECT max(start_time) FROM spans_v1(project_id = '00000000-0000-0000-0000-000000000123'"
        ),
        "got: {result}"
    );
}

/// Run the post-rewrite check on SQL as if it were the printed output.
fn post_rewrite(sql: &str, tables: &[&str]) -> Result<(), String> {
    let statement = parse_clickhouse_sql(sql).unwrap().remove(0);
    let tables = tables.iter().map(|t| t.to_string()).collect();
    QueryValidator::new().validate_post_rewrite(
        &statement,
        SAMPLE_PROJECT_ID,
        &tables,
        &HashSet::new(),
    )
}

#[test]
fn test_post_rewrite_accepts_only_views_scoped_to_this_project() {
    let scoped =
        "spans_v1(project_id = '00000000-0000-0000-0000-000000000123', policy = '{}') AS spans";
    assert!(post_rewrite(&format!("SELECT 1 FROM {scoped}"), &["spans"]).is_ok());
    assert!(
        post_rewrite(
            &format!(
                "SELECT x FROM {scoped} ARRAY JOIN tags AS x ARRAY JOIN splitByChar(',', name) AS y"
            ),
            &["spans"],
        )
        .is_ok()
    );
    assert!(
        post_rewrite(
            "WITH __lmnr_cte_c AS (SELECT 1) SELECT 1 FROM __lmnr_cte_c AS c",
            &[]
        )
        .is_ok()
    );

    for sql in [
        "SELECT 1 FROM spans".to_string(),
        "SELECT 1 FROM default.spans".to_string(),
        // Another tenant's project id.
        "SELECT 1 FROM spans_v1(project_id = 'other', policy = '{}') AS spans".to_string(),
        "SELECT 1 FROM spans_v1(policy = '{}', project_id = '00000000-0000-0000-0000-000000000123')".to_string(),
        // A view for a table the validator never saw.
        "SELECT 1 FROM traces_v1(project_id = '00000000-0000-0000-0000-000000000123') AS t".to_string(),
        "SELECT 1 FROM numbers(10)".to_string(),
        // A table hidden inside the arguments of a view or an ARRAY JOIN.
        format!(
            "SELECT 1 FROM spans_v1(project_id = '00000000-0000-0000-0000-000000000123', \
             x = (SELECT count() FROM spans)) AS s"
        ),
        format!(
            "SELECT 1 FROM {scoped} ARRAY JOIN arrayMap(x -> x, (SELECT groupArray(1) FROM spans)) AS a"
        ),
    ] {
        assert!(post_rewrite(&sql, &["spans"]).is_err(), "accepted: {sql}");
    }
}

// ----------------------------------------------------------------------------
// Tuple element access (`x.N`)
// ----------------------------------------------------------------------------

#[test]
fn test_tuple_element_access_validates() {
    let sorted = validate_ok(
        "SELECT trace_id, arraySort(x -> (x.2, x.1), groupArray((message_index, start_time))) \
         FROM spans GROUP BY trace_id",
    );
    assert!(
        contains_ws(&sorted, "arraySort(x -> (x . 2, x . 1),"),
        "{sorted}"
    );
    assert!(sorted.contains("spans_v1("), "{sorted}");

    let events = validate_ok(
        "SELECT countIf(arrayExists(e -> positionCaseInsensitive(e.3, 'error') > 0, events)) \
         FROM spans",
    );
    assert!(
        contains_ws(&events, "positionCaseInsensitive(e . 3, 'error')"),
        "{events}"
    );

    let nested = validate_ok(
        "SELECT count() FROM (SELECT trace_id, arraySort(x -> x.1, groupArray((start_time, 1))) arr \
         FROM spans GROUP BY trace_id)",
    );
    assert!(contains_ws(&nested, "arraySort(x -> x . 1,"), "{nested}");
    assert!(nested.contains("spans_v1("), "{nested}");
}

#[test]
fn test_tuple_element_access_round_trips() {
    let result = validate_ok(
        "SELECT arr[1].2, argMax((name, start_time), start_time).1, (1, 'a').2, x.2.1, \
         s.events.1, \"q\".1, -x.1 + 2 FROM spans s",
    );
    // sqlparser prints `x . 2`, which ClickHouse reads the same as `x.2`.
    for expected in [
        "arr[1] . 2",
        "argMax((name, start_time), start_time) . 1",
        "(1, 'a') . 2",
        "x . 2 . 1",
        "s.events . 1",
        "\"q\" . 1",
        "-x . 1 + 2",
    ] {
        assert!(
            contains_ws(&result, expected),
            "missing {expected}: {result}"
        );
    }
}

#[test]
fn test_tuple_access_leaves_decimals_and_literals() {
    let result =
        validate_ok("SELECT 0.5, total_tokens * .5, 'v.1', \"a.1\" FROM spans WHERE cost > 1.25");
    for expected in [
        "0.5",
        "total_tokens * .5",
        "'v.1'",
        "\"a.1\"",
        "cost > 1.25",
    ] {
        assert!(
            contains_ws(&result, expected),
            "missing {expected}: {result}"
        );
    }
}

#[test]
fn test_tuple_element_access_cannot_reach_disallowed_tables_or_columns() {
    for (query, expected) in [
        ("SELECT project_id.1 FROM spans", "project_id"),
        ("SELECT s.project_id.1 FROM spans s", "project_id"),
        ("SELECT x.1 FROM system.tables x", "not allowed"),
        ("SELECT (SELECT name FROM pg.users).1", "not allowed"),
        // A `.N` is an index on an expression only, never part of a name.
        ("SELECT * FROM spans.1", "sql parser error"),
        ("SELECT * FROM system.1.tables", "sql parser error"),
        ("SELECT s.1.* FROM spans s", "sql parser error"),
        ("SELECT s.1(name) FROM spans s", "sql parser error"),
        ("SELECT s.1.file('/etc/passwd') FROM spans s", "not allowed"),
        (
            "SELECT name FROM spans ARRAY JOIN events.1 AS e",
            "sql parser error",
        ),
    ] {
        let err = validate(query)
            .err()
            .unwrap_or_else(|| panic!("expected rejection: {query}"));
        assert!(err.contains(expected), "{query}: {err}");
    }
}

// ----------------------------------------------------------------------------
// ClickHouse forms sqlparser lacks: `WITH <expr> AS <name>`, `c ? a : b`,
// `top` as an alias, an alias inside GROUP BY, case-sensitive type names
// ----------------------------------------------------------------------------

#[test]
fn test_with_expression_alias_validates() {
    let result = validate_ok(
        "WITH JSONExtractString(output, 'content') AS payload SELECT payload FROM spans LIMIT 1",
    );
    assert!(
        contains_ws(
            &result,
            "WITH JSONExtractString(output, 'content') AS payload SELECT payload FROM spans_v1("
        ),
        "{result}"
    );
    assert!(parse_clickhouse_sql(&result).is_ok(), "{result}");

    // Items keep their order, real CTEs are still renamed, and tables inside an
    // aliased subquery are still scoped.
    let mixed = validate_ok(
        "WITH toFloat64OrNull(JSONExtractRaw(metadata, 'cost')) AS cost, \
         recent AS (SELECT id FROM traces WHERE total_cost > cost), \
         (SELECT count() FROM spans) AS \"all spans\" \
         SELECT count() / \"all spans\" FROM recent",
    );
    for expected in [
        "WITH toFloat64OrNull(JSONExtractRaw(metadata, 'cost')) AS cost, __lmnr_cte_recent AS (",
        "FROM traces_v1(",
        "), (SELECT count() FROM spans_v1(",
        ") AS \"all spans\" SELECT count() / \"all spans\" FROM __lmnr_cte_recent AS recent",
    ] {
        assert!(contains_ws(&mixed, expected), "missing {expected}: {mixed}");
    }
    assert!(parse_clickhouse_sql(&mixed).is_ok(), "{mixed}");

    let stripped = strip_literals("WITH 'secret' AS s SELECT s FROM spans").unwrap();
    assert_eq!(norm(&stripped), "WITH ? AS s SELECT s FROM spans");
}

#[test]
fn test_with_expression_alias_in_subquery_validates() {
    let result = validate_ok("SELECT count() FROM (WITH lower(name) AS n SELECT n FROM spans)");
    assert!(
        contains_ws(
            &result,
            "SELECT count() FROM (WITH lower(name) AS n SELECT n FROM spans_v1("
        ),
        "{result}"
    );

    // Every position a query opens with `(`: an IN set, a scalar subquery, a CTE
    // body, an aliased expression, after a comment. Each alias stays in its own
    // query, real CTEs are still renamed, and every table is still scoped.
    let nested = validate_ok(
        "WITH (WITH 1 AS a SELECT a + count() FROM traces) AS b, \
         t AS (WITH 2 AS a SELECT a, id FROM traces) \
         SELECT b, ( /* c */ WITH 3 AS a SELECT a) FROM spans \
         WHERE trace_id IN (WITH lower(name) AS n SELECT id FROM t WHERE n = 'x')",
    );
    for expected in [
        "WITH (WITH 1 AS a SELECT a + count() FROM traces_v1(",
        ") AS b, __lmnr_cte_t AS (WITH 2 AS a SELECT a, id FROM traces_v1(",
        "SELECT b, (WITH 3 AS a SELECT a) FROM spans_v1(",
        "trace_id IN (WITH lower(name) AS n SELECT id FROM __lmnr_cte_t AS t WHERE n = 'x')",
    ] {
        assert!(
            contains_ws(&nested, expected),
            "missing {expected}: {nested}"
        );
    }
    assert!(!nested.contains("__lmnr_expr_alias"), "{nested}");
    assert_eq!(nested.matches("__lmnr_cte_").count(), 2, "{nested}");

    let stripped =
        strip_literals("SELECT * FROM (WITH 'secret' AS s SELECT s FROM spans)").unwrap();
    assert_eq!(
        norm(&stripped),
        "SELECT * FROM (WITH ? AS s SELECT s FROM spans)"
    );
}

#[test]
fn test_case_sensitive_type_names_print_as_written() {
    let result = validate_ok(
        "SELECT CAST(name AS String), total_tokens::Float64, CAST(total_tokens AS Int64), \
         CAST(1 AS Int8), CAST(name AS Nullable(String)), CAST([name] AS Array(String)), \
         CAST(map(name, 1) AS Map(String, Int64)), CAST(name AS LowCardinality(String)) \
         FROM spans",
    );
    assert!(
        contains_ws(
            &result,
            "SELECT CAST(name AS String), total_tokens::Float64, CAST(total_tokens AS Int64), \
             CAST(1 AS Int8), CAST(name AS Nullable(String)), CAST([name] AS Array(String)), \
             CAST(map(name, 1) AS Map(String, Int64)), CAST(name AS LowCardinality(String)) \
             FROM spans_v1("
        ),
        "{result}"
    );

    // Only the type keyword changed: columns and aliases with these names are untouched.
    let names =
        validate_ok("SELECT string, int8 FROM (SELECT name AS string, 1 AS INT8 FROM spans)");
    assert!(
        contains_ws(
            &names,
            "SELECT string, int8 FROM (SELECT name AS string, 1 AS INT8 FROM spans_v1("
        ),
        "{names}"
    );
}

/// Every case-sensitive ClickHouse type family (`SELECT name FROM
/// system.data_type_families WHERE case_insensitive = 0`, ClickHouse 26.5), with
/// arguments where the family needs them. Refresh when bumping ClickHouse.
const CASE_SENSITIVE_CLICKHOUSE_TYPES: &[&str] = &[
    "AggregateFunction(uniq, UInt64)",
    "Array(UInt8)",
    "BFloat16",
    "Dynamic",
    "FixedString(4)",
    "Float32",
    "Float64",
    "GEOMETRY",
    "Geometry",
    "IPv4",
    "IPv6",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Int128",
    "Int256",
    "IntervalNanosecond",
    "IntervalMicrosecond",
    "IntervalMillisecond",
    "IntervalSecond",
    "IntervalMinute",
    "IntervalHour",
    "IntervalDay",
    "IntervalWeek",
    "IntervalMonth",
    "IntervalQuarter",
    "IntervalYear",
    "LineString",
    "LowCardinality(String)",
    "Map(String, UInt8)",
    "MultiLineString",
    "MultiPolygon",
    "Nested(a UInt8)",
    "Nothing",
    "Nullable(UInt8)",
    "Point",
    "Polygon",
    "QBit(Float32, 4)",
    "Ring",
    "SimpleAggregateFunction(sum, UInt64)",
    "String",
    "Tuple(UInt8)",
    "UInt8",
    "UInt16",
    "UInt32",
    "UInt64",
    "UInt128",
    "UInt256",
    "UUID",
    "Variant(UInt8, String)",
];

#[test]
fn test_every_case_sensitive_clickhouse_type_prints_as_written() {
    // A sqlparser bump that starts printing one of these upper-case fails here;
    // add its keyword to `CASE_SENSITIVE_TYPES`.
    for ty in CASE_SENSITIVE_CLICKHOUSE_TYPES {
        let result = validate_ok(&format!("SELECT CAST(name AS {ty}) FROM spans"));
        assert!(
            result.starts_with(&format!("SELECT CAST(name AS {ty}) FROM spans_v1(")),
            "{ty}: {result}"
        );
    }

    // sqlparser has an `Enum` node for these and prints them upper-case, which
    // ClickHouse accepts: its enum parser ignores the case of the family name.
    let result = validate_ok(
        "SELECT CAST(name AS Enum8('a' = 1)), CAST(name AS Enum16('a' = 1)) FROM spans",
    );
    assert!(
        result.starts_with(
            "SELECT CAST(name AS ENUM8('a' = 1)), CAST(name AS ENUM16('a' = 1)) FROM spans_v1("
        ),
        "{result}"
    );
}

#[test]
fn test_ternary_becomes_if() {
    let result = validate_ok(
        "SELECT JSONExtractBool(status = 'error' ? '{}' : output, 'is_error') FROM spans",
    );
    assert!(
        contains_ws(
            &result,
            "JSONExtractBool(if(status = 'error', '{}', output), 'is_error')"
        ),
        "{result}"
    );
    assert!(!result.contains('?'), "{result}");

    // ClickHouse's grouping: the condition takes an OR, the last branch an AND.
    let grouped = validate_ok(
        "SELECT name = 'a' OR name = 'b' ? 1 : total_cost > 0 AND total_tokens > 0, \
         arrayMap(x -> x > 1 ? 'big' : 'small', [1, 2]), \
         (name = 'a' ? 0 : 1) ? (SELECT count() FROM traces) : 2 FROM spans",
    );
    for expected in [
        "if(name = 'a' OR name = 'b', 1, total_cost > 0 AND total_tokens > 0)",
        "arrayMap(x -> if(x > 1, 'big', 'small'), [1, 2])",
        "if((if(name = 'a', 0, 1)), (SELECT count() FROM traces_v1(",
    ] {
        assert!(
            contains_ws(&grouped, expected),
            "missing {expected}: {grouped}"
        );
    }

    // A chain nests to the right, as in every language with the operator.
    let chained = validate_ok("SELECT name = 'a' ? 1 : name = 'b' ? 2 : 3 FROM spans");
    assert!(
        contains_ws(&chained, "if(name = 'a', 1, if(name = 'b', 2, 3))"),
        "{chained}"
    );
}

#[test]
fn test_top_alias_and_group_by_alias_validate() {
    let top = validate_ok("SELECT argMax(id, total_cost) top FROM traces");
    assert!(contains_ws(&top, "argMax(id, total_cost) AS top"), "{top}");

    let grouped =
        validate_ok("SELECT count() c FROM spans GROUP BY name, total_cost > 0 AS has_cost");
    assert!(
        contains_ws(&grouped, "GROUP BY name, total_cost > 0 AS has_cost"),
        "{grouped}"
    );

    // Only the GROUP BY list's own `AS` is an alias.
    let scoped = validate_ok(
        "SELECT has_cost, count() FROM spans \
         GROUP BY CAST(total_cost > 0 AS UInt8) AS has_cost, status = 'error' ? 1 : 0 AS failed \
         HAVING count() > 1 \
         UNION ALL SELECT name AS has_cost, 1 FROM spans",
    );
    for expected in [
        "GROUP BY CAST(total_cost > 0 AS UInt8) AS has_cost, if(status = 'error', 1, 0) AS failed HAVING",
        "UNION ALL SELECT name AS has_cost, 1 FROM spans_v1(",
    ] {
        assert!(
            contains_ws(&scoped, expected),
            "missing {expected}: {scoped}"
        );
    }
}

#[test]
fn test_new_syntax_forms_cannot_reach_disallowed_tables_or_columns() {
    for (query, expected) in [
        // WITH <expr> AS <name>
        (
            "WITH (SELECT name FROM system.tables LIMIT 1) AS t SELECT t FROM spans",
            "not allowed",
        ),
        ("WITH project_id AS p SELECT p FROM spans", "project_id"),
        (
            "WITH url('http://x') AS u SELECT u FROM spans",
            "not allowed",
        ),
        // The alias is an expression, never a table or an IN set.
        ("WITH 1 AS x SELECT * FROM x", "Table 'x' is not allowed"),
        (
            "WITH traces_agg AS t SELECT name FROM spans WHERE trace_id IN t",
            "IN must be followed by",
        ),
        // The expression cannot carry its own FROM or close the wrapping parentheses.
        (
            "WITH name FROM system.tables AS x SELECT x FROM spans",
            "sql parser error",
        ),
        (
            "WITH 1) FROM system.tables WHERE (1 AS x SELECT x FROM spans",
            "sql parser error",
        ),
        // The same, in a subquery.
        (
            "SELECT * FROM (WITH (SELECT name FROM system.tables LIMIT 1) AS t SELECT t FROM spans)",
            "not allowed",
        ),
        (
            "SELECT count() FROM (WITH project_id AS p SELECT p FROM spans)",
            "project_id",
        ),
        (
            "SELECT * FROM spans WHERE trace_id IN (WITH url('http://x') AS u SELECT u)",
            "not allowed",
        ),
        (
            "SELECT * FROM (WITH 1 AS x SELECT * FROM x)",
            "Table 'x' is not allowed",
        ),
        (
            "SELECT * FROM (WITH 1 AS x SELECT x FROM spans) AS s, x",
            "Table 'x' is not allowed",
        ),
        (
            "SELECT * FROM (WITH traces_agg AS t SELECT name, trace_id FROM spans) \
             WHERE trace_id IN t",
            "IN must be followed by",
        ),
        (
            "SELECT * FROM (WITH traces_agg AS t SELECT name FROM spans WHERE trace_id IN (t))",
            "IN must be followed by",
        ),
        (
            "WITH traces_agg AS t SELECT * FROM (SELECT name FROM spans WHERE trace_id IN t)",
            "IN must be followed by",
        ),
        (
            "SELECT * FROM (WITH name FROM system.tables AS x SELECT x FROM spans)",
            "sql parser error",
        ),
        (
            "SELECT * FROM (WITH 1) FROM system.tables WHERE (1 AS x SELECT x FROM spans)",
            "sql parser error",
        ),
        // CAST type names
        ("SELECT CAST(project_id AS String) FROM spans", "project_id"),
        (
            "SELECT project_id::Nullable(String) FROM spans",
            "project_id",
        ),
        (
            "SELECT CAST((SELECT name FROM system.tables LIMIT 1) AS String) FROM spans",
            "not allowed",
        ),
        ("SELECT url('http://x')::String FROM spans", "not allowed"),
        // Ternary
        (
            "SELECT name = 'a' ? (SELECT name FROM system.tables LIMIT 1) : 1 FROM spans",
            "not allowed",
        ),
        (
            "SELECT name = 'a' ? 1 : project_id FROM spans",
            "project_id",
        ),
        (
            "SELECT name = 'a' ? url('http://x') : 1 FROM spans",
            "not allowed",
        ),
        // GROUP BY alias
        (
            "SELECT count() FROM spans GROUP BY project_id AS p",
            "project_id",
        ),
        (
            "SELECT count() FROM spans GROUP BY (SELECT 1 FROM system.tables) AS x",
            "not allowed",
        ),
        // `top` alias
        ("SELECT name top FROM system.tables", "not allowed"),
    ] {
        let err = validate(query)
            .err()
            .unwrap_or_else(|| panic!("expected rejection: {query}"));
        assert!(err.contains(expected), "{query}: {err}");
    }

    // An alias named like a table does not exempt the table from scoping.
    for query in [
        "WITH 1 AS spans SELECT * FROM spans",
        "SELECT * FROM (WITH 1 AS spans SELECT * FROM spans)",
        "SELECT * FROM (WITH (WITH 1 AS spans SELECT 1) AS a SELECT a FROM spans)",
    ] {
        let shadow = validate_ok(query);
        assert!(contains_ws(&shadow, "FROM spans_v1("), "{shadow}");
    }
    let nested = validate_ok(
        "SELECT count() FROM spans GROUP BY (SELECT max(total_cost) FROM traces) AS top_cost",
    );
    assert!(contains_ws(&nested, "FROM traces_v1("), "{nested}");
}

#[test]
fn test_with_expression_alias_rewrite_scales_linearly() {
    // A request body may be megabytes, so the token rewrite must not be quadratic
    // in the number of WITH lists: this one has 20k.
    let items = vec!["(WITH 1 AS a, 2 AS b SELECT a + b)"; 20_000].join(", ");
    let query = format!("SELECT {items}");
    let mut parsed = parse_clickhouse_sql(&query).unwrap();
    assert_eq!(statement_sql(&mut parsed[0]), query);

    // Past the parser's depth limit nothing is rewritten, and the parser rejects it.
    let deep = format!(
        "SELECT {}1 AS a SELECT a{}",
        "(WITH ".repeat(60),
        ")".repeat(60)
    );
    let err = validate(&deep).unwrap_err();
    assert!(err.contains("sql parser error"), "{err}");
}

/// Printing a parsed statement and parsing that SQL again must give the same
/// tree, or ClickHouse would run something other than what was validated.
#[test]
fn test_new_syntax_forms_print_and_parse_back_identically() {
    for query in [
        "SELECT arraySort(x -> (x.2, x.1), groupArray((name, start_time))), arr[1].2, f(y).1.3, \
         s.events.1, -x.1 + 2 FROM spans s",
        "WITH JSONExtractString(output, 'content') AS payload, t AS (SELECT id FROM traces), \
         (SELECT count() FROM spans) AS \"all spans\", x -> x + 1 AS inc \
         SELECT payload, inc(1) FROM spans WHERE trace_id IN (SELECT id FROM t)",
        "SELECT name = 'a' OR name = 'b' ? x.1 : total_cost > 0 AND status = 'error', \
         (name = 'a' ? 0 : 1) ? 'x' : 'y' FROM spans",
        "SELECT argMax(id, total_cost) top, count() c FROM traces \
         GROUP BY status, total_cost > 0 ? 1 : 0 AS has_cost, CAST(id AS UInt8) AS sid",
        "WITH (WITH 1 AS a, (WITH 2 AS a SELECT a) AS b SELECT a + b) AS c, \
         t AS (WITH 'x' AS a SELECT a FROM spans) \
         SELECT c, (WITH 3 AS a SELECT a) FROM (WITH lower(name) AS n SELECT n FROM spans) \
         WHERE n IN (WITH 4 AS a SELECT a FROM t)",
        "SELECT CAST(name AS String), x::Float64, CAST(1 AS Int64), CAST(1 AS INT8), \
         CAST(x AS Nullable(String)), CAST(x AS Array(String)), CAST(x AS Map(String, Int8)) \
         FROM spans",
    ] {
        let mut parsed = parse_clickhouse_sql(query).unwrap_or_else(|e| panic!("{query}: {e}"));
        let printed = statement_sql(&mut parsed[0].clone());
        let reparsed = parse_clickhouse_sql(&printed).unwrap_or_else(|e| panic!("{printed}: {e}"));
        assert_eq!(parsed, reparsed, "{query}\nprinted: {printed}");
        parsed.truncate(1);
        assert_eq!(statement_sql(&mut parsed[0]), printed);
    }
}

// ----------------------------------------------------------------------------
// signal(question, type)
// ----------------------------------------------------------------------------

const OTHER_PROJECT_ID: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";

fn frustrated() -> signal::Question {
    signal::Question::new("Is the user frustrated?", signal::AnswerType::Bool)
}

/// The answer key `project`'s answers to "Is the user frustrated?" are saved under.
fn frustrated_key(project: &str) -> String {
    signal::AnswerSecret::for_tests().key(Uuid::parse_str(project).unwrap(), &frustrated())
}

#[test]
fn test_signal_becomes_a_scoped_answer_lookup() {
    let result = validate_ok(
        "SELECT id, signal('Is the user frustrated?', 'bool') AS frustrated FROM traces \
         WHERE start_time > now() - INTERVAL 1 DAY",
    );
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    assert!(contains_ws(
        &result,
        &format!(
            "JSONExtract(dictGetOrNull('trace_answers_dict', 'value', ('{key}', traces.id)), \
             'Nullable(Bool)') AS frustrated"
        )
    ));
    assert!(contains_ws(
        &result,
        &format!("traces_v1(project_id = '{SAMPLE_PROJECT_ID}'")
    ));
}

#[test]
fn test_an_unaliased_signal_column_is_named_after_its_sql() {
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    for (query, name) in [
        (
            "SELECT signal('Is the user frustrated?', 'bool') FROM traces",
            "signal('Is the user frustrated?', 'bool')",
        ),
        (
            "SELECT id, coalesce(signal('Is the user frustrated?', 'bool'), false) FROM traces",
            "coalesce(signal('Is the user frustrated?', 'bool'), false)",
        ),
        // An outer `SELECT *` shows the subquery's names.
        (
            "SELECT * FROM (SELECT id, signal('Is the user frustrated?', 'bool') FROM traces)",
            "signal('Is the user frustrated?', 'bool')",
        ),
    ] {
        let result = validate_ok(query);
        assert!(
            contains_ws(&result, &format!(") AS `{name}`")),
            "{query}\n{result}"
        );
        // The key is only in the lookup, never in a column name.
        assert_eq!(result.matches(&key).count(), 1, "{result}");
    }

    let result = validate_ok(
        "SELECT signal('Is the user frustrated?', 'bool') AS frustrated, id FROM traces",
    );
    assert!(
        contains_ws(&result, "'Nullable(Bool)') AS frustrated"),
        "{result}"
    );
    assert!(!result.contains('`'), "{result}");
}

/// A generated name holds an answer, so the asking query's other clauses can't use it, as
/// with any alias of one: a quoted reference would otherwise reach the answer in `skip`.
#[test]
fn test_a_generated_column_name_counts_as_an_answer() {
    for query in [
        "SELECT id, signal('Is the user frustrated?', 'bool') FROM traces \
         WHERE `signal('Is the user frustrated?', 'bool')`",
        "SELECT id, signal('Is the user frustrated?', 'bool') FROM traces \
         ORDER BY `signal('Is the user frustrated?', 'bool')` LIMIT 5",
        "SELECT id, signal('Is the user frustrated?', 'bool'), \
         NOT `signal('Is the user frustrated?', 'bool')` AS calm FROM traces WHERE calm",
    ] {
        let err = validate(query).unwrap_err();
        assert!(err.contains("can't use the answers"), "{query}: {err}");
    }
    // Wrapping the query is the way to filter by it.
    validate_ok(
        "SELECT * FROM (SELECT id, signal('Is the user frustrated?', 'bool') FROM traces) \
         WHERE `signal('Is the user frustrated?', 'bool')`",
    );
}

/// The limit is in characters, as the error says, not UTF-8 bytes.
#[test]
fn test_a_signal_question_is_limited_in_characters() {
    let ask =
        |question: &str| validate(&format!("SELECT signal('{question}', 'bool') FROM traces"));
    // 2,000 characters, 4,000 bytes.
    assert!(ask(&"é".repeat(2_000)).is_ok());
    let err = ask(&"é".repeat(2_001)).unwrap_err();
    assert!(err.contains("1 to 2000 characters"), "{err}");
}

#[test]
fn test_a_generated_column_name_names_one_column() {
    for query in [
        "SELECT signal('Is the user frustrated?', 'bool'), \
         id AS `signal('Is the user frustrated?', 'bool')` FROM traces",
        // Two questions whose names only differ by a character the name replaces.
        "SELECT signal('a\\\\b', 'bool'), signal('a/b', 'bool') FROM traces",
    ] {
        let err = validate(query).unwrap_err();
        assert!(
            err.contains("another column has that name"),
            "{query}: {err}"
        );
    }
    // The same call twice is one column, as ClickHouse names it.
    validate_ok(
        "SELECT signal('Is the user frustrated?', 'bool'), \
         signal('Is the user frustrated?', 'bool') FROM traces",
    );
}

/// The name comes from text the user wrote and is added after validation: it must print and
/// re-parse as the same identifier whatever the question holds.
#[test]
fn test_a_signal_column_name_never_needs_escaping() {
    let result = validate_ok(
        "SELECT signal('Uses `tick`` or a \\\\ path?\nOr \\'quotes\\'', 'bool') FROM traces",
    );
    let alias = result
        .rsplit_once(" AS `")
        .and_then(|(_, rest)| rest.split_once("` FROM"))
        .map(|(alias, _)| alias)
        .unwrap_or_else(|| panic!("{result}"));
    assert!(
        alias.starts_with("signal('Uses 'tick'' or a / path?"),
        "{alias}"
    );
    assert!(!alias.contains(['`', '\\', '\n']), "{alias}");
}

#[test]
fn test_answer_keys_are_secret_per_project_and_question() {
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    assert_eq!(key.len(), 64);
    assert!(key.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(key, frustrated_key(SAMPLE_PROJECT_ID));
    assert_ne!(key, frustrated_key(OTHER_PROJECT_ID));
    // Neither the project id nor the question hash is in it, or anywhere in the lookup.
    let result = validate_ok("SELECT signal('Is the user frustrated?', 'bool') FROM traces");
    let lookup = &result[..result.find("FROM").unwrap()];
    assert!(!lookup.contains(SAMPLE_PROJECT_ID), "{lookup}");
    assert!(!lookup.contains(&frustrated().hash), "{lookup}");
    assert!(!lookup.contains("toUUID"), "{lookup}");
    let question = signal::Question::new("Is the user frustrated?", signal::AnswerType::String);
    let project = Uuid::parse_str(SAMPLE_PROJECT_ID).unwrap();
    assert_ne!(
        key,
        signal::AnswerSecret::for_tests().key(project, &question)
    );
}

/// A query can redefine `toUUID` or `tuple` with a `WITH` lambda, or name a lambda parameter
/// `traces`. The key is a secret literal, so redefining `toUUID` changes nothing, and the
/// other two forms are rejected.
#[test]
fn test_signal_lookups_cannot_be_pointed_at_another_project() {
    let other_trace = "11111111-2222-3333-4444-555555555555";
    let err = validate(&format!(
        "WITH p -> CAST('{OTHER_PROJECT_ID}' AS UUID) AS toUUID \
         SELECT arrayMap(traces -> signal('Is the user frustrated?', 'bool'), \
         CAST([tuple('{other_trace}')] AS Array(Tuple(id UUID)))) AS answer FROM traces"
    ))
    .unwrap_err();
    assert!(err.contains("lambda"), "{err}");

    let result = validate_ok(&format!(
        "WITH (x -> CAST('{OTHER_PROJECT_ID}', 'UUID')) AS toUUID \
         SELECT id, signal('Is the user frustrated?', 'bool') AS f FROM traces"
    ));
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    assert!(
        contains_ws(&result, &format!("('{key}', traces.id)")),
        "{result}"
    );
    assert!(!result.contains(&frustrated_key(OTHER_PROJECT_ID)));

    let err = validate(&format!(
        "WITH (a, b) -> CAST('({OTHER_PROJECT_ID}, x, {other_trace})', \
         'Tuple(UUID, String, UUID)') AS tuple \
         SELECT id, signal('Is the user frustrated?', 'bool') AS f FROM traces"
    ))
    .unwrap_err();
    assert!(err.contains("names something tuple"), "{err}");
}

#[test]
fn test_signal_rejects_names_that_shadow_its_trace_id() {
    for query in [
        "WITH CAST(tuple(toUUID('00000000-0000-0000-0000-000000000001')), 'Tuple(id UUID)') AS t \
         SELECT signal('q', 'bool') FROM traces t",
        "SELECT 1 AS traces, signal('q', 'bool') FROM traces",
        "SELECT signal('q', 'bool') AS T FROM traces t",
        "SELECT arrayMap(t -> t, [1]) AS a, signal('q', 'bool') FROM traces t",
        "SELECT * FROM (SELECT signal('q', 'bool') AS f FROM traces t) \
         WHERE f AND arrayExists(t -> t > 0, [1])",
        "WITH t AS (SELECT 1) SELECT * FROM (SELECT signal('q', 'bool') AS f FROM traces t)",
    ] {
        let err = validate(query).expect_err(query);
        assert!(
            err.contains("nothing else in the query may be named"),
            "{query}: {err}"
        );
    }
    // A `tuple` lambda keeps the project's own key but picks the trace (`(key, t.id)` calls it).
    for query in [
        "WITH (a, b) -> CAST(a, 'Tuple(String, UUID)') AS tuple \
         SELECT signal('q', 'bool') FROM traces",
        "WITH (a, b) -> CAST(a, 'Tuple(String, UUID)') AS TUPLE \
         SELECT * FROM (SELECT signal('q', 'bool') FROM traces)",
        "WITH x -> x AS JSONExtract SELECT signal('q', 'bool') FROM traces",
        "SELECT * FROM (SELECT signal('q', 'bool') AS f FROM traces) WHERE f \
         AND arrayExists(isNotNull -> 1, [1])",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("names something"), "{query}: {err}");
    }
    for query in [
        "SELECT arrayMap(x -> signal('q', 'bool'), [1]) FROM traces",
        "SELECT * FROM (SELECT arrayMap(x -> signal('q', 'bool'), [1]) AS a FROM traces)",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("inside a lambda"), "{query}: {err}");
    }
    for query in [
        "SELECT * FROM (SELECT id, signal('q', 'bool') AS f FROM traces t) t WHERE f",
        "WITH x -> x + 1 AS inc SELECT signal('q', 'bool'), inc(1) FROM traces",
        "SELECT arrayMap(x -> x, [1]), signal('q', 'bool') FROM traces t",
        "SELECT id AS t_id, signal('q', 'bool') FROM traces t",
    ] {
        validate_ok(query);
    }
}

#[test]
fn test_signal_uses_the_traces_alias_of_its_query() {
    let result = validate_ok(
        "SELECT c, count() FROM (SELECT signal('Category?', ['refund', 'complaint']) AS c, \
         signal('Is the user frustrated?', 'bool') AS f, signal('Summary', 'string') AS s \
         FROM traces AS t) WHERE f GROUP BY c ORDER BY any(s)",
    );
    assert_eq!(norm(&result).matches("dictGetOrNull").count(), 3);
    assert_eq!(norm(&result).matches("t.id))").count(), 3);
    assert!(contains_ws(&result, "'Nullable(String)'"));
    assert!(!result.contains("signal("));
}

#[test]
fn test_signal_with_a_limit_orders_by_the_trace_id_last() {
    let result = validate_ok(
        "SELECT id, signal('q', 'bool') AS f FROM traces AS t ORDER BY start_time DESC LIMIT 10",
    );
    assert!(contains_ws(
        &result,
        "ORDER BY start_time DESC, t.id LIMIT 10"
    ));
    let result = validate_ok("SELECT signal('q', 'bool') FROM traces LIMIT 10");
    assert!(contains_ws(&result, "ORDER BY traces.id LIMIT 10"));

    // No limit, an aggregating query, or no signal(): the order is left alone.
    for query in [
        "SELECT signal('q', 'bool') FROM traces ORDER BY start_time",
        "SELECT f, count() FROM (SELECT signal('q', 'bool') AS f FROM traces) GROUP BY f LIMIT 3",
        "SELECT id FROM traces ORDER BY start_time LIMIT 10",
    ] {
        let result = norm(&validate_ok(query));
        assert!(
            !result.contains("traces.id LIMIT")
                && !result.ends_with("start_time, traces.id")
                && !result.contains("ORDER BY traces.id"),
            "{query}: {result}"
        );
    }
}

#[test]
fn test_signal_in_a_cte_is_read_by_the_outer_query() {
    let result = validate_ok(
        "WITH asked AS (SELECT id, signal('q', 'bool') AS f FROM traces LIMIT 10) \
         SELECT * FROM asked WHERE f OR id = toUUID('00000000-0000-0000-0000-0000000000aa') \
         ORDER BY f LIMIT 5",
    );
    assert!(contains_ws(&result, "ORDER BY traces.id LIMIT 10)"));
    assert_eq!(norm(&result).matches("dictGetOrNull").count(), 1);
    assert!(contains_ws(&result, "ORDER BY f LIMIT 5"));
}

#[test]
fn test_signal_question_hash_depends_on_text_and_type() {
    let a = signal::Question::new(" Is the user frustrated? ", signal::AnswerType::Bool);
    let b = signal::Question::new("Is the user frustrated?", signal::AnswerType::Bool);
    let c = signal::Question::new("Is the user frustrated?", signal::AnswerType::String);
    assert_eq!(a.hash, b.hash);
    assert_ne!(b.hash, c.hash);
    assert_eq!(a.hash.len(), 64);
}

#[test]
fn test_signal_score_is_a_range_from_zero() {
    let result =
        validate_ok("SELECT signal('How frustrated? 0 calm, 5 angry', [0, 5]) FROM traces");
    assert!(contains_ws(&result, "traces.id)), 'Nullable(UInt8)')"));
    let score = |max| signal::Question::new("q", signal::AnswerType::Score { max }).hash;
    let number = signal::Question::new("q", signal::AnswerType::Number).hash;
    assert_ne!(score(5), score(3));
    assert_ne!(score(5), number);
}

#[test]
fn test_signal_is_rejected_where_the_feature_is_off() {
    let validator = QueryValidator::new().with_sql_signal(false);
    for query in [
        "SELECT id, signal('q', 'bool') FROM traces",
        "SELECT id FROM traces WHERE __lmnr_answered('q', 'bool')",
    ] {
        let err = validator
            .validate_and_secure_query(query, SAMPLE_PROJECT_ID, "{}")
            .unwrap_err();
        assert!(err.contains("not available"), "{query}: {err}");
    }
    assert!(
        validator
            .validate_and_secure_query("SELECT id FROM traces", SAMPLE_PROJECT_ID, "{}")
            .is_ok()
    );
}

#[test]
fn test_signal_outside_a_traces_query_is_rejected() {
    for query in [
        "SELECT signal('q', 'bool') FROM spans",
        "SELECT signal('q', 'bool') FROM traces JOIN spans ON spans.trace_id = traces.id",
        "SELECT id FROM traces WHERE id IN (SELECT trace_id FROM spans WHERE signal('q', 'bool'))",
        "SELECT signal('q', 'bool')",
    ] {
        let err = validate(query).expect_err(query);
        assert!(err.contains("FROM traces"), "{query}: {err}");
    }
}

#[test]
fn test_signal_in_a_traces_subquery_is_scoped_to_it() {
    let result = validate_ok(
        "SELECT count() FROM (SELECT id, signal('q', 'number') AS n FROM traces) WHERE n > 1",
    );
    assert!(contains_ws(
        &result,
        "traces.id)), 'Nullable(Float64)') AS n"
    ));
}

#[test]
fn test_signal_arguments_must_be_literals_of_a_known_type() {
    for query in [
        "SELECT signal(name, 'bool') FROM traces",
        "SELECT signal('q') FROM traces",
        "SELECT signal('q', 'date') FROM traces",
        "SELECT signal('q', ['only']) FROM traces",
        "SELECT signal('q', ['a', 'a']) FROM traces",
        "SELECT signal('', 'bool') FROM traces",
        "SELECT signal('q', [1, 5]) FROM traces",
        "SELECT signal('q', [0, 6]) FROM traces",
        "SELECT signal('q', [0, 0]) FROM traces",
        "SELECT signal('q', [0, 1, 2]) FROM traces",
        "SELECT signal('q', [0, 2.5]) FROM traces",
        "SELECT signal('q', [0, 'a']) FROM traces",
    ] {
        assert!(validate(query).is_err(), "{query} should be rejected");
    }
}

#[test]
fn test_user_written_answer_lookup_is_still_blocked() {
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    let err = validate(&format!(
        "SELECT dictGetOrNull('trace_answers_dict', 'value', ('{key}', traces.id)) FROM traces"
    ))
    .unwrap_err();
    assert!(err.contains("dictgetornull"), "{err}");
}

#[test]
fn test_only_lookups_the_rewrite_made_pass_the_post_rewrite_scan() {
    let lookup = |key: &str| {
        parse_clickhouse_sql(&format!(
            "SELECT dictGetOrNull('trace_answers_dict', 'value', ('{key}', t.id))"
        ))
        .unwrap()
        .remove(0)
    };
    let key = frustrated_key(SAMPLE_PROJECT_ID);
    let made = HashSet::from([key.clone()]);
    let validator = QueryValidator::new();
    let scan = |statement: &Statement| {
        validator.validate_post_rewrite(statement, SAMPLE_PROJECT_ID, &BTreeSet::new(), &made)
    };
    assert!(scan(&lookup(&key)).is_ok());
    let err = scan(&lookup(&frustrated_key(OTHER_PROJECT_ID))).unwrap_err();
    assert!(err.contains("dictgetornull"), "{err}");
    // The old key shape, by project id and question hash.
    let old = parse_clickhouse_sql(&format!(
        "SELECT dictGetOrNull('trace_answers_dict', 'value', \
         (toUUID('{SAMPLE_PROJECT_ID}'), '{}', t.id))",
        frustrated().hash
    ))
    .unwrap()
    .remove(0);
    assert!(scan(&old).unwrap_err().contains("dictgetornull"));
}

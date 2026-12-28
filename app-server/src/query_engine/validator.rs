//! Secure query validation and view-function rewriting for the in-process
//! query engine. Ported from `query-engine/src/query_validator.py`.
//!
//! This is a security boundary: it enforces SELECT-only access, blocks
//! ClickHouse functions that can reach the filesystem / network / other
//! tenants, rejects `project_id` access and unknown table-qualified columns,
//! and rewrites allowed table references to their project-scoped view
//! functions (`_v0`, or `_v1` for `spans` and `traces`).

use std::any::TypeId;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;

use sqlparser::ast::{
    AccessExpr, BinaryOperator, Cte, CteAsMaterialized, Expr, Function, FunctionArg,
    FunctionArgExpr, FunctionArgumentList, FunctionArguments, Ident, InTarget, JoinOperator,
    ObjectName, ObjectNamePart, OrderBy, OrderByExpr, OrderByKind, OrderByOptions, Query, Select,
    SelectItem, SetExpr, Statement, TableAlias, TableFactor, TableFunctionArgs, TableWithJoins,
    UnaryOperator, Value, ValueWithSpan, Visit, VisitMut, Visitor, VisitorMut,
};
use sqlparser::dialect::{ClickHouseDialect, Dialect};
use sqlparser::keywords::Keyword;
use sqlparser::parser::{Parser, ParserError};
use sqlparser::tokenizer::{Span, Token, TokenWithSpan, Tokenizer, Whitespace};
use uuid::Uuid;

use super::signal::{self, AnswerSecret};
use crate::features::{Feature, is_feature_enabled};

const VIEW_VERSION: &str = "v0";
/// `spans` and `traces` moved to `_v1` views when they gained the `policy`
/// argument (migration 64, docs/internal/rbac.md): parameterized views have no
/// default arguments. Views created with `policy` keep `_v0`.
const POLICY_VIEW_VERSION: &str = "v1";
const SPANS_TABLE: &str = "spans";

/// The table whose view an allowlisted name reads; resolves name aliases.
fn source_table(table_name: &str) -> &str {
    if table_name == EVALUATION_TRIALS_TABLE {
        EVALUATION_DATAPOINTS_TABLE
    } else {
        table_name
    }
}

/// Whether `table_name` resolves to a view that takes `policy`.
fn takes_policy(table_name: &str) -> bool {
    table_name == SPANS_TABLE
        || table_name == TRACES_TABLE
        || table_name == TRAJECTORIES_TABLE
        || table_name == TRAJECTORY_MESSAGES_TABLE
}

fn view_version(table_name: &str) -> &'static str {
    if table_name == SPANS_TABLE || table_name == TRACES_TABLE {
        POLICY_VIEW_VERSION
    } else {
        VIEW_VERSION
    }
}

/// The project-scoped view an allowlisted table name is rewritten to.
fn view_name(table_name: &str) -> String {
    let source = source_table(table_name);
    format!("{source}_{}", view_version(source))
}

/// The `traces_v1` view is parameterized by `min_start_time` / `max_start_time`,
/// which narrow the scan before the trace rows are materialized. These bounds are
/// derived from the user's WHERE filters on `start_time` / `end_time` (padded ±3h,
/// see [`START_TIME_PADDING`]); when the query has no time filter on traces, the
/// broad epoch defaults below are used so every trace is visible.
const TRACES_TABLE: &str = "traces";
/// One row per trace with its LLM messages (`trajectories_v0`, ClickHouse
/// migration 95). Takes `policy` and the same start_time bounds as `traces`.
const TRAJECTORIES_TABLE: &str = "trajectories";
/// One row per message of the same conversations (`trajectory_messages_v0`). Takes
/// `policy`, the same bounds, and `roles` (empty-array sentinel, see
/// [`scalar_ids_arg`]) so a caller filtering on `role` skips reading the content
/// of the other messages, such as large tool results.
const TRAJECTORY_MESSAGES_TABLE: &str = "trajectory_messages";
/// Takes the same start_time bounds plus `eval_ids`, whose empty-array sentinel
/// means "no filter" (see [`scalar_ids_arg`]).
const EVALUATION_DATAPOINTS_TABLE: &str = "evaluation_datapoints";
/// User-facing name for `evaluation_datapoints` (one row per trial). Both names
/// are allowlisted and rewrite to the same `evaluation_datapoints_v0` view.
const EVALUATION_TRIALS_TABLE: &str = "evaluation_trials";
/// These three all resolve cluster membership through `signal_event_summaries`
/// internally, whose sort key is `(project_id, signal_id, cluster_id, event_id, ...)`.
/// They take a `signal_ids` array (same empty-sentinel semantics as `eval_ids`,
/// see [`scalar_ids_arg`]) so a caller that knows its signal narrows that scan
/// instead of reading every signal in the project.
const SIGNAL_EVENTS_TABLE: &str = "signal_events";
const SIGNAL_EVENTS_ALL_TABLE: &str = "signal_events_all";
const EVENT_CLUSTERS_ALL_TABLE: &str = "event_clusters_all";
/// `signal_event_clusters`' own sort key is `(project_id, signal_id, id)`, so
/// `clusters_v0` takes `signal_ids` too — pushed straight into its own
/// `PREWHERE` rather than an internal subquery, since it reads that table
/// directly.
const CLUSTERS_TABLE: &str = "clusters";
/// 1970-01-01 UTC — the lower default when the query has no lower time bound.
/// `trajectories_v0` / `trajectory_messages_v0` read this pair of defaults as
/// "no bound" (migration 95).
const DEFAULT_MIN_START_TIME: &str = "1970-01-01 00:00:00";
/// 2099-12-31 UTC — the upper default when the query has no upper time bound.
const DEFAULT_MAX_START_TIME: &str = "2099-12-31 00:00:00";
/// Safety pad applied to the derived bounds. Because PREWHERE filters BEFORE
/// FINAL, a newer version of a row could shift its `start_time` in a way that
/// would drop it from a too-tight range; padding by 3h keeps such rows in scope
/// (we prefer underfiltering / a slower query to overfiltering / wrong data).
const START_TIME_PADDING: &str = "INTERVAL 3 HOUR";
/// Date-truncation functions on `start_time` / `end_time` whose argument's day
/// (or larger) bucket we can safely treat as a bound. For `f(start_time) OP x`
/// we treat `x` as a bound on the column value: a `>=`/`>` gives a lower bound,
/// a `<=`/`<` an upper bound, and `=` gives both. The ±3h pad plus the original
/// WHERE (kept intact) absorbs the intra-bucket slack for the sub-day buckets;
/// for day-and-larger buckets we additionally widen the upper `=` bound by the
/// bucket width so a `toStartOfMonth(start_time) = X` still sees the whole month.
fn bucket_width_interval(func: &str) -> Option<&'static str> {
    // Upper-bound widening for an equality on a truncation function: the value
    // is the start of the bucket, so the real upper edge is value + width.
    Some(match func {
        "tostartofminute" => "INTERVAL 1 MINUTE",
        "tostartoffiveminutes" => "INTERVAL 5 MINUTE",
        "tostartoftenminutes" => "INTERVAL 10 MINUTE",
        "tostartoffifteenminutes" => "INTERVAL 15 MINUTE",
        "tostartofhour" => "INTERVAL 1 HOUR",
        "todate" | "tostartofday" => "INTERVAL 1 DAY",
        "tomonday" | "tostartofweek" => "INTERVAL 7 DAY",
        "tostartofmonth" => "INTERVAL 1 MONTH",
        "tostartofquarter" => "INTERVAL 3 MONTH",
        "tostartofyear" => "INTERVAL 1 YEAR",
        _ => return None,
    })
}

/// ClickHouse functions that can access the filesystem, network, or other
/// external resources. Checked against every function call and relation name
/// in the parsed AST to prevent injection via any user-controlled SQL path.
fn blocked_functions() -> &'static HashSet<&'static str> {
    use std::sync::OnceLock;
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| {
        [
            // Filesystem access
            "file",
            "filecluster",
            // Network / remote table access
            "url",
            "urlcluster",
            "remote",
            "remotesecure",
            "hascolumnintable",
            // S3 / cloud storage. The lakehouse readers (`iceberg*`, `deltaLake*`,
            // `hudi*`, `paimon*`) and `arrowFlight` are prefix-blocked instead —
            // each is a family of ~10 per-backend variants.
            "s3",
            "s3cluster",
            "gcs",
            "oss",
            "cosn",
            "hdfs",
            "hdfscluster",
            "hive",
            "ytsaurus",
            // Other table functions that can read external data
            "jdbc",
            "odbc",
            "mysql",
            "postgresql",
            "mongodb",
            "redis",
            "sqlite",
            "input",
            // Cluster execution
            "cluster",
            "clusterallreplicas",
            // Table functions that read other tables by name/regex, so they
            // sidestep the allowlist. Unreachable from `FROM` (the allowlist
            // rejects the name), but an `ARRAY JOIN` operand skips that check.
            // The list is the `reads a table/dictionary by name` subset of
            // `system.table_functions` (checked on 26.4) — re-derive it from
            // there when bumping ClickHouse. `mergeTree*` is prefix-blocked.
            "merge",
            "loop",
            "dictionary",
            "view",
            "viewifpermitted",
            "viewexplain",
            "prometheusquery",
            "prometheusqueryrange",
            // The TimeSeries-engine readers. Exact-matched, NOT prefixed: 30-odd
            // legitimate scalar/aggregate `timeSeries*` functions share the
            // prefix, and two of them (`timeSeriesTagsToGroup`,
            // `timeSeriesTagsGroupToTags`) even extend `timeseriestags`.
            "timeseriesdata",
            "timeseriestags",
            "timeseriesmetrics",
            "timeseriesselector",
            // Misc dangerous
            "executable",
            "azureblobstorage",
            "azureblobstoragecluster",
            // DoS via server-side delays
            "sleep",
            "sleepeachrow",
            // Dictionary / join-table access (bypasses table validation). The
            // `dictGet*` / `joinGet*` families are also caught by prefix in
            // `is_blocked_function`; the explicit entries document intent.
            "dictget",
            "dictgetordefault",
            "dictgetornull",
            "dicthas",
            "joinget",
            "joingetornull",
            // Server memory layout disclosure
            "addresstoline",
            "addresstolinewithinlines",
            "addresstosymbol",
            "demangle",
        ]
        .into_iter()
        .collect()
    })
}

/// Functions that tell the caller about our server, its configuration or its session.
/// Kept apart from `blocked_functions` because some are ordinary words (`version`,
/// `user`): they are matched on calls only, so a CTE may still have such a name.
/// Names are lowercased and include every alias (`system.functions.alias_to`, checked
/// on 26.5) — re-derive the list from there when bumping ClickHouse.
const SERVER_INFO_FUNCTIONS: &[&str] = &[
    // Server identity and build
    "version",
    "revision",
    "buildid",
    "serveruuid",
    "hostname",
    "fqdn",
    "fullhostname",
    "displayname",
    "uptime",
    "zookeepersessionuptime",
    "servertimezone",
    "getoskernelversion",
    "tcpport",
    "getserverport",
    "showcertificate",
    "shardnum",
    "shardcount",
    "tid",
    "filesystemavailable",
    "filesystemcapacity",
    "filesystemunreserved",
    // Configuration
    "getsetting",
    "getsettingordefault",
    "getserversetting",
    "getmergetreesetting",
    "getmacro",
    "globalvariable",
    "getmaxtablenamelengthfordatabase",
    // User, roles and database
    "user",
    "currentuser",
    "current_user",
    "authuser",
    "authenticateduser",
    "currentroles",
    "enabledroles",
    "defaultroles",
    "currentprofiles",
    "enabledprofiles",
    "defaultprofiles",
    "database",
    "schema",
    "currentdatabase",
    "current_database",
    "currentschemas",
    "current_schemas",
    // Query and connection
    "queryid",
    "query_id",
    "currentqueryid",
    "current_query_id",
    "initialqueryid",
    "initial_query_id",
    "connectionid",
    "connection_id",
    "getclienthttpheader",
];

/// Function-name prefixes that cover an entire family of dangerous functions
/// whose typed/suffixed variants would otherwise slip past the exact-match set
/// (e.g. `dictGetString`, `dictGetUInt64`, `dictGetHierarchy`, `dictIsIn`,
/// `joinGetOrNull`). Matched against the lowercased last name part.
///
/// The table-function families are here rather than in `blocked_functions`
/// because each ships ~10 per-backend variants (`icebergS3Cluster`,
/// `deltaLakeAzure`, …) and ClickHouse keeps adding to them — `mergeTree*` alone
/// went from one function to six in three releases. Deliberate collateral: the
/// harmless scalars `mergeTreePartInfo`, `icebergBucket`, `icebergHash` and
/// `icebergTruncate` are blocked too. Do NOT add a `view` prefix here — this is
/// matched against CTE references as well, so it would reject a user CTE named
/// `view_data`.
const BLOCKED_FUNCTION_PREFIXES: &[&str] = &[
    "dictget",
    "dicthas",
    "dictis",
    "joinget",
    "mergetree",
    "iceberg",
    "deltalake",
    "hudi",
    "paimon",
    "arrowflight",
];

/// Returns true if a (lowercased) function / relation name is blocked, by exact
/// match against `blocked_functions` or by dangerous-family prefix. Centralising
/// the decision keeps the relation scanner, expression scanner, and the
/// json_to_sql raw-expression path consistent.
fn is_blocked_function(name: &str) -> bool {
    blocked_functions().contains(name)
        || BLOCKED_FUNCTION_PREFIXES
            .iter()
            .any(|p| name.starts_with(p))
}

/// `is_blocked_function` for a name that is being called.
fn is_blocked_call(name: &str) -> bool {
    is_blocked_function(name) || SERVER_INFO_FUNCTIONS.contains(&name)
}

/// Scan an expression subtree for any blocked function call (used by the
/// json_to_sql raw-expression validator). Returns the blocked name if found.
pub fn find_blocked_function_in_expr(expr: &Expr) -> Option<String> {
    let mut scan = BlockedScanner::default();
    let _ = expr.visit(&mut scan);
    scan.blocked
}

/// `ClickHouseDialect` with what upstream `sqlparser` still gets wrong about
/// ClickHouse relaxed back to what ClickHouse accepts:
///
/// 1. **Optional `INTERVAL` unit qualifier.** Upstream
///    `ClickHouseDialect::require_interval_qualifier()` returns `true`, making
///    `Parser::parse_interval` hard-require a temporal-unit keyword after the
///    value, so `INTERVAL '1 day'` (unit inside the string, as ClickHouse and
///    Postgres both accept) errors. Flipping that flag back to the trait default
///    (`false`) makes the parser produce an `Interval` with `leading_field:
///    None`, which round-trips verbatim — the unit token can't be synthesized at
///    the token level because `Interval`'s `Display` would then append it
///    (`INTERVAL '1 day' SECOND`) and corrupt the SQL sent to ClickHouse.
///    Upstream issue: https://github.com/apache/datafusion-sqlparser-rs/issues/2390
///
/// 2. **ClickHouse forms sqlparser lacks**: the ternary `c ? a : b`, `top` as an
///    implicit column alias, and `expr AS alias` inside `GROUP BY` (on the `AS`
///    tokens `mark_group_by_aliases` retagged).
///
/// Every other `Dialect` method delegates to the wrapped `ClickHouseDialect`, so
/// this is ClickHouse parsing in every respect except those relaxations. NOTE:
/// the delegation list mirrors `ClickHouseDialect`'s overrides for the pinned
/// sqlparser version — re-check it when bumping the crate.
#[derive(Debug, Default, Clone, Copy)]
struct ClickHouseOptionalIntervalDialect(ClickHouseDialect);

impl Dialect for ClickHouseOptionalIntervalDialect {
    // Report ClickHouseDialect's identity so `dialect_of!(self is
    // ClickHouseDialect)` checks inside the parser (e.g. parametric aggregate
    // functions `quantile(0.9)(duration)`) still take the ClickHouse path. The
    // `Dialect::dialect()` override is the upstream-blessed way to wrap a
    // dialect without losing its type identity.
    fn dialect(&self) -> TypeId {
        self.0.dialect()
    }

    // Make the interval unit qualifier optional (relaxation #1).
    fn require_interval_qualifier(&self) -> bool {
        false
    }

    fn parse_infix(
        &self,
        parser: &mut Parser,
        expr: &Expr,
        _precedence: u8,
    ) -> Option<Result<Expr, ParserError>> {
        match &parser.peek_token_ref().token {
            Token::CustomBinaryOperator(_) => Some(parse_group_by_alias(parser, expr)),
            Token::Placeholder(mark) if mark == "?" => Some(parse_ternary(parser, expr)),
            _ => None,
        }
    }

    fn get_next_precedence(&self, parser: &Parser) -> Option<Result<u8, ParserError>> {
        match &parser.peek_token_ref().token {
            Token::CustomBinaryOperator(_) => Some(Ok(ALIAS_PREC)),
            Token::Placeholder(mark) if mark == "?" => Some(Ok(TERNARY_PREC)),
            // ClickHouse has no `a:b` access, so a `:` only ends a ternary's first branch.
            Token::Colon => Some(Ok(self.prec_unknown())),
            _ => None,
        }
    }

    fn is_column_alias(&self, kw: &Keyword, parser: &mut Parser) -> bool {
        *kw == Keyword::TOP || self.0.is_column_alias(kw, parser)
    }

    // Everything else forwards verbatim to ClickHouseDialect.
    fn is_identifier_start(&self, ch: char) -> bool {
        self.0.is_identifier_start(ch)
    }
    fn is_identifier_part(&self, ch: char) -> bool {
        self.0.is_identifier_part(ch)
    }
    fn identifier_quote_style(&self, identifier: &str) -> Option<char> {
        self.0.identifier_quote_style(identifier)
    }
    fn is_table_factor(&self, kw: &Keyword, parser: &mut Parser) -> bool {
        self.0.is_table_factor(kw, parser)
    }
    fn supports_string_literal_column_alias(&self, explicit: bool) -> bool {
        self.0.supports_string_literal_column_alias(explicit)
    }
    fn supports_string_literal_table_alias(&self, explicit: bool) -> bool {
        self.0.supports_string_literal_table_alias(explicit)
    }
    fn supports_string_literal_backslash_escape(&self) -> bool {
        self.0.supports_string_literal_backslash_escape()
    }
    fn supports_select_wildcard_except(&self) -> bool {
        self.0.supports_select_wildcard_except()
    }
    fn describe_requires_table_keyword(&self) -> bool {
        self.0.describe_requires_table_keyword()
    }
    fn supports_limit_comma(&self) -> bool {
        self.0.supports_limit_comma()
    }
    fn supports_insert_table_function(&self) -> bool {
        self.0.supports_insert_table_function()
    }
    fn supports_insert_format(&self) -> bool {
        self.0.supports_insert_format()
    }
    fn supports_numeric_literal_underscores(&self) -> bool {
        self.0.supports_numeric_literal_underscores()
    }
    fn supports_partition_by_after_order_by(&self) -> bool {
        self.0.supports_partition_by_after_order_by()
    }
    fn supports_array_join_syntax(&self) -> bool {
        self.0.supports_array_join_syntax()
    }
    fn supports_array_typedef_with_parentheses(&self) -> bool {
        self.0.supports_array_typedef_with_parentheses()
    }
    fn supports_map_typedef_with_parentheses(&self) -> bool {
        self.0.supports_map_typedef_with_parentheses()
    }
    fn supports_dictionary_syntax(&self) -> bool {
        self.0.supports_dictionary_syntax()
    }
    fn supports_in_unparenthesized_expr(&self) -> bool {
        self.0.supports_in_unparenthesized_expr()
    }
    fn supports_global_in(&self) -> bool {
        self.0.supports_global_in()
    }
    fn supports_lambda_functions(&self) -> bool {
        self.0.supports_lambda_functions()
    }
    fn supports_from_first_select(&self) -> bool {
        self.0.supports_from_first_select()
    }
    fn supports_order_by_all(&self) -> bool {
        self.0.supports_order_by_all()
    }
    fn supports_group_by_expr(&self) -> bool {
        self.0.supports_group_by_expr()
    }
    fn supports_group_by_with_modifier(&self) -> bool {
        self.0.supports_group_by_with_modifier()
    }
    fn supports_nested_comments(&self) -> bool {
        self.0.supports_nested_comments()
    }
    fn supports_hash_comment(&self) -> bool {
        self.0.supports_hash_comment()
    }
    fn requires_hash_comment_space(&self) -> bool {
        self.0.requires_hash_comment_space()
    }
    fn supports_optimize_table(&self) -> bool {
        self.0.supports_optimize_table()
    }
    fn supports_prewhere(&self) -> bool {
        self.0.supports_prewhere()
    }
    fn supports_with_fill(&self) -> bool {
        self.0.supports_with_fill()
    }
    fn supports_limit_by(&self) -> bool {
        self.0.supports_limit_by()
    }
    fn supports_interpolate(&self) -> bool {
        self.0.supports_interpolate()
    }
    fn supports_settings(&self) -> bool {
        self.0.supports_settings()
    }
    fn supports_select_format(&self) -> bool {
        self.0.supports_select_format()
    }
    fn supports_select_wildcard_replace(&self) -> bool {
        self.0.supports_select_wildcard_replace()
    }
    fn supports_comma_separated_trim(&self) -> bool {
        self.0.supports_comma_separated_trim()
    }
    fn supports_alter_column_position(&self) -> bool {
        self.0.supports_alter_column_position()
    }
    fn supports_tuple_element_access(&self) -> bool {
        self.0.supports_tuple_element_access()
    }
}

/// ClickHouse binds `c ? a : b` below `OR`; a GROUP BY alias binds below that.
const TERNARY_PREC: u8 = 2;
const ALIAS_PREC: u8 = 1;

/// `c ? a : b` is `if(c, a, b)`, right-associative. ClickHouse wants parentheses
/// around a nested one, so this accepts slightly more than it does.
fn parse_ternary(parser: &mut Parser, condition: &Expr) -> Result<Expr, ParserError> {
    parser.advance_token();
    let then = parser.parse_subexpr(TERNARY_PREC - 1)?;
    parser.expect_token(&Token::Colon)?;
    let otherwise = parser.parse_subexpr(TERNARY_PREC - 1)?;
    Ok(function_call(
        "if",
        vec![condition.clone(), then, otherwise],
    ))
}

fn parse_group_by_alias(parser: &mut Parser, expr: &Expr) -> Result<Expr, ParserError> {
    parser.advance_token();
    Ok(Expr::Named {
        expr: Box::new(expr.clone()),
        name: parser.parse_identifier()?,
    })
}

pub(crate) fn function_call(name: &str, args: Vec<Expr>) -> Expr {
    Expr::Function(Function {
        name: ObjectName(vec![ObjectNamePart::Identifier(Ident::new(name))]),
        uses_odbc_syntax: false,
        parameters: FunctionArguments::None,
        args: FunctionArguments::List(FunctionArgumentList {
            duplicate_treatment: None,
            args: args
                .into_iter()
                .map(|arg| FunctionArg::Unnamed(FunctionArgExpr::Expr(arg)))
                .collect(),
            clauses: vec![],
        }),
        filter: None,
        null_treatment: None,
        over: None,
        within_group: vec![],
    })
}

pub(crate) fn parse_clickhouse_sql(sql: &str) -> Result<Vec<Statement>, ParserError> {
    let (tokens, expr_aliases) = rewrite_with_expr_aliases(tokenize(sql)?);
    let mut statements = parse_tokens(tokens, |parser| parser.parse_statements())?;
    if !expr_aliases.is_empty() {
        let mut tagger = ExprAliasTagger(&expr_aliases);
        for statement in &mut statements {
            let _ = VisitMut::visit(statement, &mut tagger);
        }
    }
    Ok(statements)
}

/// Tags the CTEs `rewrite_with_expr_aliases` built, in every query. ClickHouse CTEs
/// never parse with `materialized` set, so it is free to carry the tag; printed by
/// mistake, it is a syntax error.
struct ExprAliasTagger<'a>(&'a HashSet<Span>);

impl VisitorMut for ExprAliasTagger<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        for cte in query.with.iter_mut().flat_map(|with| &mut with.cte_tables) {
            if self.0.contains(&cte.alias.name.span) {
                cte.materialized = Some(CteAsMaterialized::NotMaterialized);
            }
        }
        ControlFlow::Continue(())
    }
}

/// Parse a single scalar expression with the same ClickHouse dialect used for
/// statements. Used to build the `min_start_time` / `max_start_time` bound
/// arguments injected into the `traces_v1(...)` view function.
fn parse_ch_expr(sql: &str) -> Result<Expr, ParserError> {
    parse_tokens(tokenize(sql)?, |parser| parser.parse_expr())
}

fn tokenize(sql: &str) -> Result<Vec<TokenWithSpan>, ParserError> {
    let dialect = ClickHouseOptionalIntervalDialect::default();
    // Tokenize WITH locations: the validator later identifies ARRAY JOIN array
    // columns by their source span, so spans must survive into the parsed AST.
    Ok(Tokenizer::new(&dialect, sql).tokenize_with_location()?)
}

fn parse_tokens<T>(
    mut tokens: Vec<TokenWithSpan>,
    parse: impl FnOnce(&mut Parser) -> Result<T, ParserError>,
) -> Result<T, ParserError> {
    unmark_case_sensitive_types(&mut tokens);
    mark_group_by_aliases(&mut tokens);
    let dialect = ClickHouseOptionalIntervalDialect::default();
    let mut parser = Parser::new(&dialect).with_tokens_with_locations(tokens);
    parse(&mut parser)
}

/// sqlparser prints these types upper-case (`STRING`), and ClickHouse type names are
/// case-sensitive. As plain words they parse as `DataType::Custom`, printed as written.
/// Every other case-sensitive family already prints in ClickHouse's case, which
/// `test_every_case_sensitive_clickhouse_type_prints_as_written` checks.
const CASE_SENSITIVE_TYPES: &[Keyword] = &[
    Keyword::STRING,
    Keyword::FLOAT64,
    Keyword::INT64,
    Keyword::INT8,
];

fn unmark_case_sensitive_types(tokens: &mut [TokenWithSpan]) {
    for token in tokens {
        if let Token::Word(word) = &mut token.token
            && CASE_SENSITIVE_TYPES.contains(&word.keyword)
        {
            word.keyword = Keyword::NoKeyword;
        }
    }
}

fn is_space(token: &TokenWithSpan) -> bool {
    matches!(token.token, Token::Whitespace(_))
}

/// sqlparser's recursion limit. Every bracket level costs the parser at least one
/// level, so a WITH nested deeper is rejected anyway and is not rewritten.
const MAX_WITH_DEPTH: usize = 50;

/// `WITH <expr> AS <name>` is ClickHouse's expression alias, which sqlparser's CTE
/// grammar cannot hold. Where a WITH opens the statement or a parenthesized query,
/// each such item is re-tokened as `<name> AS (SELECT (<expr>))` so it parses as a
/// CTE of that query. Returns the name spans, by which those CTEs are tagged: the
/// passes then leave their names alone, and `statement_sql` prints the original
/// form back.
fn rewrite_with_expr_aliases(tokens: Vec<TokenWithSpan>) -> (Vec<TokenWithSpan>, HashSet<Span>) {
    struct WithList {
        /// Bracket depth of the list's WITH.
        depth: usize,
        /// Where the current item starts in `out`.
        item: usize,
    }
    let mut names = HashSet::new();
    let mut out = Vec::with_capacity(tokens.len());
    // Lists still open, innermost last. Items are separated by commas at the
    // list's depth and end at its SELECT.
    let mut lists: Vec<WithList> = Vec::new();
    let mut depth = 0usize;
    let mut opens_query = true;
    for token in tokens {
        if is_space(&token) {
            out.push(token);
            continue;
        }
        match token.token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => {
                // Closed before its SELECT: leave the list as written, for the
                // parser to reject.
                if lists.last().is_some_and(|list| list.depth == depth) {
                    lists.pop();
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        let next_opens_query = token.token == Token::LParen;
        let ends_list = is_keyword(&token, Keyword::SELECT);
        let starts_list = is_keyword(&token, Keyword::WITH) && opens_query;
        match lists.last_mut() {
            Some(list) if list.depth == depth && (ends_list || token.token == Token::Comma) => {
                rewrite_with_item(&mut out, list.item, &mut names);
                out.push(token);
                list.item = out.len();
                if ends_list {
                    lists.pop();
                }
            }
            _ => out.push(token),
        }
        if starts_list && depth <= MAX_WITH_DEPTH {
            lists.push(WithList {
                depth,
                item: out.len(),
            });
        }
        opens_query = next_opens_query;
    }
    (out, names)
}

/// Rewrites `out[start..]`, one WITH item, if it is `<expr> AS <name>`.
fn rewrite_with_item(out: &mut Vec<TokenWithSpan>, start: usize, names: &mut HashSet<Span>) {
    let words: Vec<usize> = (start..out.len()).filter(|&i| !is_space(&out[i])).collect();
    let [_, .., as_keyword, name] = words[..] else {
        return;
    };
    if !is_keyword(&out[as_keyword], Keyword::AS) || !matches!(out[name].token, Token::Word(_)) {
        return;
    }
    names.insert(out[name].span);
    let mut item = out.split_off(start);
    let alias = item.split_off(as_keyword - start);
    out.extend([alias[name - as_keyword].clone(), alias[0].clone()]);
    out.extend(
        [Token::LParen, Token::make_keyword("SELECT"), Token::LParen].map(TokenWithSpan::wrap),
    );
    out.extend(item);
    out.extend([Token::RParen, Token::RParen].map(TokenWithSpan::wrap));
}

fn is_keyword(token: &TokenWithSpan, keyword: Keyword) -> bool {
    matches!(&token.token, Token::Word(word) if word.keyword == keyword)
}

/// The `<expr>` of a `WITH <expr> AS <name>` item, which parses as a tagged CTE
/// (see `rewrite_with_expr_aliases`). `None` for a real CTE.
fn with_expr_alias(cte: &Cte) -> Option<&Expr> {
    cte.materialized.as_ref()?;
    match cte.query.body.as_ref() {
        SetExpr::Select(select) => match select.projection.as_slice() {
            [SelectItem::UnnamedExpr(Expr::Nested(expr))] => Some(expr),
            _ => None,
        },
        _ => None,
    }
}

/// The statement as SQL. sqlparser prints every CTE as `name AS (query)`, so each
/// expression alias is printed as a marked, emptied CTE and then replaced by
/// `<expr> AS <name>`.
pub(crate) fn statement_sql(statement: &mut Statement) -> String {
    let mut marker = ExprAliasMarker {
        prefix: format!("__lmnr_expr_alias_{}_", Uuid::new_v4().simple()),
        items: Vec::new(),
    };
    let _ = VisitMut::visit(statement, &mut marker);
    let mut sql = String::new();
    marker.expand(&statement.to_string(), &mut sql);
    sql
}

/// Renames each expression alias to `<prefix><index>` and empties its query, so
/// that it prints short and is found by one scan of the output.
struct ExprAliasMarker {
    /// Random, so no identifier or literal in the query contains it.
    prefix: String,
    /// (printed marked CTE, `<expr> AS <name>`) by index. An item's `<expr>`
    /// holds the marked form of any alias nested in it.
    items: Vec<(String, String)>,
}

impl ExprAliasMarker {
    /// Appends `text` to `sql` with every marked CTE replaced by its item.
    fn expand(&self, text: &str, sql: &mut String) {
        let mut rest = text;
        while let Some(at) = rest.find(&self.prefix) {
            sql.push_str(&rest[..at]);
            rest = &rest[at..];
            let digits = &rest[self.prefix.len()..];
            let end = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            let item = digits[..end]
                .parse::<usize>()
                .ok()
                .and_then(|index| self.items.get(index))
                .filter(|(marked, _)| rest.starts_with(marked.as_str()));
            match item {
                Some((marked, item)) => {
                    self.expand(item, sql);
                    rest = &rest[marked.len()..];
                }
                None => {
                    sql.push_str(&self.prefix);
                    rest = &rest[self.prefix.len()..];
                }
            }
        }
        sql.push_str(rest);
    }
}

impl VisitorMut for ExprAliasMarker {
    type Break = ();

    // Post-order: an alias nested in another's expression is marked first.
    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        for cte in query.with.iter_mut().flat_map(|with| &mut with.cte_tables) {
            let Some(expr) = with_expr_alias(cte) else {
                continue;
            };
            let item = format!("{expr} AS {}", cte.alias.name);
            cte.alias.name = Ident::new(format!("{}{}", self.prefix, self.items.len()));
            if let SetExpr::Select(select) = cte.query.body.as_mut() {
                select.projection.clear();
            }
            self.items.push((cte.to_string(), item));
        }
        ControlFlow::Continue(())
    }
}

/// Clauses that end a GROUP BY list.
const AFTER_GROUP_BY: &[Keyword] = &[
    Keyword::WITH,
    Keyword::HAVING,
    Keyword::WINDOW,
    Keyword::QUALIFY,
    Keyword::ORDER,
    Keyword::LIMIT,
    Keyword::OFFSET,
    Keyword::FETCH,
    Keyword::UNION,
    Keyword::EXCEPT,
    Keyword::INTERSECT,
    Keyword::SETTINGS,
    Keyword::FORMAT,
    Keyword::INTO,
];

/// ClickHouse accepts `expr AS alias` in a GROUP BY list; sqlparser stops at the
/// `AS`. Retag it as an operator no ClickHouse query lexes to, which the dialect
/// parses into `Expr::Named`.
fn mark_group_by_aliases(tokens: &mut [TokenWithSpan]) {
    let mut depth = 0usize;
    // Bracket depth of every GROUP BY list still open.
    let mut lists: Vec<usize> = Vec::new();
    let mut after_group = false;
    for token in tokens.iter_mut() {
        let keyword = match &token.token {
            Token::Whitespace(_) => continue,
            Token::Word(word) => word.keyword,
            _ => Keyword::NoKeyword,
        };
        match &token.token {
            Token::LParen | Token::LBracket | Token::LBrace => depth += 1,
            Token::RParen | Token::RBracket | Token::RBrace => {
                depth = depth.saturating_sub(1);
                lists.retain(|&list| list <= depth);
            }
            _ if keyword == Keyword::BY && after_group => lists.push(depth),
            _ if lists.last() != Some(&depth) => {}
            _ if keyword == Keyword::AS => {
                token.token = Token::CustomBinaryOperator("AS".to_string());
            }
            _ if AFTER_GROUP_BY.contains(&keyword) => {
                lists.pop();
            }
            _ => {}
        }
        after_group = keyword == Keyword::GROUP;
    }
}

#[derive(Debug, Clone)]
pub struct TableSchema {
    pub allowed_columns: HashSet<&'static str>,
}

impl TableSchema {
    fn is_column_allowed(&self, column: &str) -> bool {
        let lower = column.to_lowercase();
        self.allowed_columns
            .iter()
            .any(|c| c.to_lowercase() == lower)
    }
}

#[derive(Clone)]
pub struct TableRegistry {
    tables: HashMap<&'static str, TableSchema>,
}

impl Default for TableRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn schema(cols: &[&'static str]) -> TableSchema {
    TableSchema {
        allowed_columns: cols.iter().copied().collect(),
    }
}

impl TableRegistry {
    pub fn new() -> Self {
        let mut tables: HashMap<&'static str, TableSchema> = HashMap::new();

        let spans_columns = [
            "span_id",
            "status",
            "name",
            "path",
            "parent_span_id",
            "span_type",
            "start_time",
            "end_time",
            "duration",
            "input",
            "output",
            "input_preview",
            "output_preview",
            "request_model",
            "response_model",
            "model",
            "provider",
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "reasoning_tokens",
            "input_cost",
            "output_cost",
            "total_cost",
            "attributes",
            "trace_id",
            "tags",
            "tool_definitions",
            "events",
        ];

        let traces_columns = [
            "id",
            "trace_type",
            "metadata",
            "start_time",
            "end_time",
            "duration",
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
            "reasoning_tokens",
            "input_cost",
            "output_cost",
            "total_cost",
            "status",
            "user_id",
            "session_id",
            "top_span_id",
            "top_span_name",
            "top_span_type",
            "tags",
            "trace_tags",
            "span_names",
            "agent_input",
            "internal_metadata",
            "has_browser_session",
            "signal_events",
            "clusters",
            "agent_versions",
            "release",
        ];

        // Extracted agent outputs live in their own view (`trace_outputs_v0`,
        // backed by the `trace_agent_output` RMT): the dict-resolving join was
        // too expensive to keep inside the hot traces view. `agent_output` is
        // the winning span's full output-message array (Array(String), one raw
        // message JSON per element).
        // The time column is `start_time` (the owning trace's), NOT `updated_at`.
        // Listing `updated_at` let a table-qualified reference pass validation and
        // then fail in ClickHouse, while the real `start_time` was rejected here.
        let trace_outputs_columns = ["trace_id", "start_time", "agent_output"];

        // `trajectory` is a JSON array of the trace's LLM messages, each once.
        // Kept out of `traces`: the view joined there would run on every
        // traces query, selected or not.
        let trajectories_columns = ["trace_id", "start_time", "trajectory"];
        // The same messages one per row; `role` filters skip other messages' content.
        let trajectory_messages_columns = [
            "trace_id",
            "start_time",
            "message_index",
            "span_id",
            "is_output",
            "position",
            "role",
            "message",
        ];

        let dataset_datapoints_columns = [
            "id",
            "created_at",
            "dataset_id",
            "dataset_name",
            "data",
            "target",
            "metadata",
            "task_id",
        ];

        let signal_runs_columns = [
            "project_id",
            "signal_id",
            "job_id",
            "trigger_id",
            "trace_id",
            "run_id",
            "status",
            "event_id",
            "error_message",
            "mode",
            "updated_at",
            "input_tokens",
            "cache_read_tokens",
            "output_tokens",
            "source",
        ];

        let signal_events_columns = [
            "id",
            "project_id",
            "signal_id",
            "signal_name",
            "trace_id",
            "run_id",
            "name",
            "payload",
            "timestamp",
            "severity",
            "clusters",
            "leaf_clusters",
            "cluster_details",
            "signal_version",
        ];

        let logs_columns = [
            "log_id",
            "project_id",
            "time",
            "observed_time",
            "severity_number",
            "severity_text",
            "body",
            "attributes",
            "trace_id",
            "span_id",
            "flags",
            "event_name",
        ];

        let labeling_queue_items_columns = [
            "id",
            "queue_id",
            "payload",
            "metadata",
            "status",
            "edit",
            "created_at",
            "updated_at",
        ];

        let evaluation_datapoints_columns = [
            "id",
            "evaluation_id",
            "evaluation_name",
            "data",
            "target",
            "metadata",
            "executor_output",
            "index",
            "task_id",
            "task_version_hash",
            "trace_id",
            "group_id",
            "scores",
            "updated_at",
            "created_at",
            "dataset_id",
            "dataset_datapoint_id",
            "dataset_datapoint_created_at",
            "duration",
            "input_cost",
            "output_cost",
            "total_cost",
            "start_time",
            "end_time",
            "input_tokens",
            "output_tokens",
            "total_tokens",
            "trace_status",
            "trace_metadata",
            "trace_tags",
            "top_span_id",
            "trace_spans",
        ];

        // No `path`: the ancestor chain is internal to the views (it expands a
        // trace's leaf `cluster_ids` into leaf + ancestors). Callers walk the
        // hierarchy with `parent_id`.
        let clusters_columns = [
            "id",
            "signal_id",
            "name",
            "level",
            "parent_id",
            "num_signal_events",
            "num_children_clusters",
            "created_at",
            "updated_at",
        ];

        let event_clusters_all_columns = [
            "event_id",
            "cluster_id",
            "signal_id",
            "level",
            "cluster_name",
            "parent_id",
            "num_signal_events",
            "num_children_clusters",
            "created_at",
            "updated_at",
        ];

        // Signal, evaluation and dataset definitions, reached through the `pg`
        // PostgreSQL database engine and their `_v0` views. Do not add `pg` or a
        // wildcard — the engine mirrors the whole schema.
        let signals_columns = [
            "id",
            "name",
            "prompt",
            "fields",
            // Deprecated, always empty (CH migration 98); kept so older queries still run.
            "structured_output_schema",
            "metadata",
            "llm_model",
            "created_at",
            "version",
        ];
        let evaluations_columns = ["id", "name", "group_id", "metadata", "created_at"];
        let datasets_columns = ["id", "name", "indexed_on", "created_at"];
        let dashboards_columns = ["id", "name", "created_at"];
        let alerts_columns = ["id", "name", "type", "signal_id", "metadata", "created_at"];
        let alert_targets_columns = [
            "id",
            "alert_id",
            "type",
            "channel_id",
            "channel_name",
            "email",
            "created_at",
        ];
        let alert_filters_columns = ["id", "alert_id", "value", "created_at"];
        let table_views_columns = [
            "id",
            "resource",
            "name",
            "config",
            "created_at",
            "updated_at",
        ];
        let agents_columns = ["id", "name", "agent_hash", "release_mode", "created_at"];
        let agent_versions_columns = [
            "id",
            "agent_id",
            "version_number",
            "version_hash",
            "shown_version_hash",
            "deleted_at",
            "created_at",
        ];
        let dashboard_charts_columns = [
            "id",
            "dashboard_id",
            "name",
            "query",
            "settings",
            "created_at",
        ];

        tables.insert("spans", schema(&spans_columns));
        tables.insert("traces", schema(&traces_columns));
        tables.insert("trace_outputs", schema(&trace_outputs_columns));
        tables.insert(TRAJECTORIES_TABLE, schema(&trajectories_columns));
        tables.insert(
            TRAJECTORY_MESSAGES_TABLE,
            schema(&trajectory_messages_columns),
        );
        tables.insert("dataset_datapoints", schema(&dataset_datapoints_columns));
        // same columns as dataset_datapoints, but the _v0 view only exposes the
        // latest version of each datapoint
        tables.insert(
            "dataset_datapoint_versions",
            schema(&dataset_datapoints_columns),
        );
        tables.insert(
            EVALUATION_DATAPOINTS_TABLE,
            schema(&evaluation_datapoints_columns),
        );
        tables.insert(
            EVALUATION_TRIALS_TABLE,
            schema(&evaluation_datapoints_columns),
        );
        tables.insert("signal_runs", schema(&signal_runs_columns));
        tables.insert("signal_events", schema(&signal_events_columns));
        tables.insert("logs", schema(&logs_columns));
        tables.insert(
            "labeling_queue_items",
            schema(&labeling_queue_items_columns),
        );
        tables.insert("clusters", schema(&clusters_columns));
        // L0-inclusive variants
        tables.insert("signal_events_all", schema(&signal_events_columns));
        tables.insert("event_clusters_all", schema(&event_clusters_all_columns));
        tables.insert("signals", schema(&signals_columns));
        tables.insert("evaluations", schema(&evaluations_columns));
        tables.insert("datasets", schema(&datasets_columns));
        tables.insert("dashboards", schema(&dashboards_columns));
        tables.insert("alerts", schema(&alerts_columns));
        tables.insert("alert_targets", schema(&alert_targets_columns));
        tables.insert("alert_filters", schema(&alert_filters_columns));
        tables.insert("table_views", schema(&table_views_columns));
        tables.insert("agents", schema(&agents_columns));
        tables.insert("agent_versions", schema(&agent_versions_columns));
        tables.insert("dashboard_charts", schema(&dashboard_charts_columns));

        Self { tables }
    }

    pub fn is_table_allowed(&self, table_name: &str) -> bool {
        self.tables.contains_key(table_name.to_lowercase().as_str())
    }

    pub fn get_table_schema(&self, table_name: &str) -> Option<&TableSchema> {
        self.tables.get(table_name.to_lowercase().as_str())
    }
}

/// A query that passed validation, rewritten to its scoped views.
#[derive(Debug, Clone)]
pub struct ValidatedQuery {
    pub query: String,
    /// Allowlisted tables the query reads, sorted.
    pub tables: Vec<String>,
}

#[derive(Clone)]
pub struct QueryValidator {
    registry: TableRegistry,
    /// What `signal()` answers are keyed with; `None` where `Feature::SqlSignal` is off (or
    /// `AEAD_SECRET_KEY` is missing), and then `signal()` can't be used at all.
    answers: Option<&'static AnswerSecret>,
}

impl Default for QueryValidator {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryValidator {
    pub fn new() -> Self {
        Self {
            registry: TableRegistry::new(),
            answers: is_feature_enabled(Feature::SqlSignal)
                .then(AnswerSecret::get)
                .flatten(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_sql_signal(self, sql_signal: bool) -> Self {
        Self {
            answers: sql_signal.then(AnswerSecret::for_tests),
            ..self
        }
    }

    /// Validates and secures a SQL query using virtual views. Returns the
    /// rewritten query and the tables it reads, or an error message describing
    /// why it was rejected. `policy` is the JSON `AccessPolicy` literal passed
    /// to every view that takes one (`{}` = unrestricted).
    pub fn validate_and_secure_query(
        &self,
        sql_query: &str,
        project_id: &str,
        policy: &str,
    ) -> Result<ValidatedQuery, String> {
        let mut statements =
            parse_clickhouse_sql(sql_query).map_err(|e| format!("Query validation failed: {e}"))?;

        if statements.len() != 1 {
            return Err("Only SELECT statements are allowed".to_string());
        }
        let mut statement = statements.remove(0);

        normalize_heredocs(&mut statement);
        self.validate_security(&statement)?;
        // Reject CTEs that shadow an allowlisted physical table. CTE-name
        // collection (`collect_cte_names`) is global, not lexically scoped, so a
        // CTE named `spans` defined in an inner scope would otherwise make the
        // rewriter skip an outer `FROM spans` (the real physical table) — a
        // cross-tenant leak. Forbidding the collision keeps the invariant
        // "allowlisted name ⇒ always a physical table ⇒ always rewritten".
        self.validate_cte_names(&statement)?;

        // ARRAY JOIN right-hand sides are array columns or expressions over
        // them, not table references — identified by source span so the passes
        // below can skip them instead of rewriting them into `_v0(...)`. Only
        // operands proven not to be tables are recorded; anything else is
        // rejected here. Runs after `validate_cte_names` because it relies on
        // that invariant.
        let array_join_operands = collect_array_join_operands(&statement, &self.registry)?;

        let tables = self.validate_tables_and_columns(&statement, &array_join_operands)?;

        let mut answer_keys = HashSet::new();
        if let Statement::Query(query) = &statement
            && signal::count_calls(query) > 0
        {
            let answers = self
                .answers
                .ok_or("signal() is not available on this deployment")?;
            signal::find_analysis(query)?;
            let project_id = Uuid::parse_str(project_id)
                .map_err(|_| "signal() needs a project id".to_string())?;
            let mut signals = SignalRewriter {
                answers,
                project_id,
                answer_keys: HashSet::new(),
                scopes: Vec::new(),
                error: None,
            };
            let _ = VisitMut::visit(&mut statement, &mut signals);
            if let Some(e) = signals.error {
                return Err(e);
            }
            answer_keys = signals.answer_keys;
        }

        let cte_names = collect_cte_names(&statement);
        let mut rewriter = ViewRewriter {
            registry: &self.registry,
            project_id,
            policy,
            cte_names,
            array_join_operands: &array_join_operands,
            where_stack: Vec::new(),
            error: None,
        };
        let _ = VisitMut::visit(&mut statement, &mut rewriter);
        if let Some(e) = rewriter.error {
            return Err(e);
        }

        strip_settings(&mut statement);

        let (query, executed) = print_for_clickhouse(&statement)?;

        // Defense-in-depth on the statement ClickHouse will run, re-parsed from
        // the SQL we send: every relation must be a view scoped to this project
        // (for a table validated above) or a renamed CTE, and no blocked function
        // may have been introduced. Checked structurally, never by source span:
        // the rewriter synthesizes nodes whose spans can collide with the
        // user's, which once let an `ARRAY JOIN` exemption hide a `FROM spans`.
        self.validate_post_rewrite(&executed, project_id, &tables, &answer_keys)?;

        Ok(ValidatedQuery {
            query,
            tables: tables.into_iter().collect(),
        })
    }

    /// Reject any CTE whose name collides with an allowlisted physical table.
    fn validate_cte_names(&self, statement: &Statement) -> Result<(), String> {
        for name in collect_cte_names(statement) {
            if self.registry.is_table_allowed(&name) {
                return Err(format!(
                    "CTE name '{name}' collides with a protected table name"
                ));
            }
            if !is_simple_ident(&name) {
                return Err(format!(
                    "CTE name '{name}' must contain only letters, digits and underscores"
                ));
            }
        }
        Ok(())
    }

    /// Re-scan the statement that will run: assert every table reference is a
    /// view of a validated table scoped to `project_id`, or a renamed CTE, and
    /// that no blocked function was introduced.
    fn validate_post_rewrite(
        &self,
        statement: &Statement,
        project_id: &str,
        tables: &BTreeSet<String>,
        answer_keys: &HashSet<String>,
    ) -> Result<(), String> {
        // The rewriter's `signal()` lookups are the only dictionary reads allowed through.
        let mut scan = BlockedScanner {
            blocked: None,
            answer_keys: Some(answer_keys),
        };
        let _ = statement.visit(&mut scan);
        if let Some(name) = scan.blocked {
            return Err(format!("Function '{name}' is not allowed"));
        }

        let mut checker = PostRewriteChecker {
            project_id,
            views: tables.iter().map(|t| view_name(t)).collect(),
            array_join_operands: HashSet::new(),
            error: None,
        };
        let _ = statement.visit(&mut checker);
        if let Some(e) = checker.error {
            return Err(e);
        }
        Ok(())
    }

    fn validate_security(&self, statement: &Statement) -> Result<(), String> {
        // Only SELECT statements are allowed.
        match statement {
            Statement::Query(_) => {}
            _ => return Err("Only SELECT statements are allowed".to_string()),
        }

        // `WITH ... INSERT INTO ...` parses as a query whose body is the write.
        if statement.visit(&mut WriteBodyScanner).is_break() {
            return Err("Only SELECT statements are allowed".to_string());
        }

        // Block dangerous functions / table functions that can access external
        // resources. They appear either as call expressions or as relation
        // names (table functions like remote / s3 / mysql).
        let mut scan = BlockedScanner::default();
        let _ = statement.visit(&mut scan);
        if let Some(name) = scan.blocked {
            return Err(format!("Function '{name}' is not allowed"));
        }

        Ok(())
    }

    fn validate_tables_and_columns(
        &self,
        statement: &Statement,
        array_join_operands: &HashSet<Span>,
    ) -> Result<BTreeSet<String>, String> {
        let cte_names = collect_cte_names(statement);
        let mut checker = TableColumnChecker {
            registry: &self.registry,
            cte_names: &cte_names,
            array_join_operands,
            tables: BTreeSet::new(),
            error: None,
        };
        let _ = statement.visit(&mut checker);
        if let Some(e) = checker.error {
            return Err(e);
        }
        Ok(checker.tables)
    }
}

/// Lowercased last identifier of a relation name (matches sqlglot `Table.name`).
fn relation_table_name(name: &ObjectName) -> String {
    name.0
        .last()
        .map(object_name_part_ident)
        .unwrap_or_default()
        .to_lowercase()
}

fn object_name_part_ident(part: &ObjectNamePart) -> String {
    match part {
        ObjectNamePart::Identifier(ident) => ident.value.clone(),
        other => other.to_string(),
    }
}

/// Every CTE is renamed to this prefix before the query reaches ClickHouse.
/// ClickHouse scopes CTEs lexically (a CTE body cannot see itself, a subquery
/// cannot see a sibling's WITH) but `collect_cte_names` is global, so a name
/// exempted from the allowlist as a CTE could still resolve to a real `default`
/// table there. Renamed, such a reference names a table that does not exist.
const CTE_PREFIX: &str = "__lmnr_cte_";

fn cte_ident(name: &str) -> Ident {
    Ident::new(format!("{CTE_PREFIX}{}", name.to_lowercase()))
}

/// Only an unqualified name can refer to a CTE; `pg.users` never does, whatever
/// the query's CTEs are called.
fn is_cte_reference(name: &ObjectName, cte_names: &HashSet<String>) -> bool {
    name.0.len() == 1 && cte_names.contains(&relation_table_name(name))
}

/// Renamed CTEs are printed unquoted, so their names must need no quoting.
fn is_simple_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `in`, `notIn`, `nullIn`, `notNullIn`, each with an optional `global` prefix
/// and `IgnoreSet` suffix: the function forms of `IN`.
fn is_in_function(name: &str) -> bool {
    let name = name.strip_prefix("global").unwrap_or(name);
    let name = name.strip_suffix("ignoreset").unwrap_or(name);
    matches!(name, "in" | "notin" | "nullin" | "notnullin")
}

/// The right operand of `x IN y` / `in(x, y)` when it is a single expression.
/// ClickHouse reads a lone name there as a whole table (`x IN default.traces_agg`
/// scans it unscoped) unless a column in scope has that name, so the operand is checked
/// against an allowlist ([`is_in_set`]).
fn in_set_operand(expr: &Expr) -> Option<&Expr> {
    match expr {
        Expr::In {
            target: InTarget::List(list),
            ..
        } if list.len() == 1 => Some(deparen(&list[0])),
        Expr::Function(f) if is_in_function(&relation_table_name(&f.name)) => match &f.args {
            FunctionArguments::List(list) => match list.args.as_slice() {
                [_, FunctionArg::Unnamed(FunctionArgExpr::Expr(set))] => Some(deparen(set)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

const IN_FUNCTION_ARGUMENTS: &str = "The function form of IN takes a value and a set";

/// `in(...)` called with anything but a value and a set expression (an aliased or
/// named argument, a subquery in place of the list): the set can't be checked.
fn is_malformed_in_function(expr: &Expr) -> bool {
    matches!(expr, Expr::Function(f) if is_in_function(&relation_table_name(&f.name)))
        && in_set_operand(expr).is_none()
}

/// Expressions ClickHouse evaluates as a set of values, never as a table name.
fn is_in_set(set: &Expr) -> bool {
    match deparen(set) {
        Expr::Value(_)
        | Expr::TypedString(_)
        | Expr::Interval(_)
        | Expr::Function(_)
        | Expr::Cast { .. }
        | Expr::Case { .. }
        | Expr::Tuple(_)
        | Expr::Array(_)
        | Expr::Dictionary(_)
        | Expr::Subquery(_)
        | Expr::BinaryOp { .. } => true,
        // A sign doesn't make a name an expression.
        Expr::UnaryOp {
            op: UnaryOperator::Plus,
            expr,
        } => is_in_set(expr),
        Expr::UnaryOp { .. } => true,
        // `f(x)[1]` is `arrayElement` and `t.1` is `tupleElement`; a chain of names alone
        // could print as `db.table`.
        Expr::CompoundFieldAccess { access_chain, .. } => {
            access_chain.iter().any(|access| match access {
                AccessExpr::Subscript(_) => true,
                AccessExpr::Dot(field) => matches!(
                    field,
                    Expr::Value(v) if matches!(v.value, Value::Number(..))
                ),
            })
        }
        _ => false,
    }
}

fn in_set_operand_mut(expr: &mut Expr) -> Option<&mut Expr> {
    match expr {
        Expr::In {
            target: InTarget::List(list),
            ..
        } if list.len() == 1 => Some(deparen_mut(&mut list[0])),
        Expr::Function(f) if is_in_function(&relation_table_name(&f.name)) => match &mut f.args {
            FunctionArguments::List(list) => match list.args.as_mut_slice() {
                [_, FunctionArg::Unnamed(FunctionArgExpr::Expr(set))] => Some(deparen_mut(set)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// A `{name:Identifier}` placeholder is substituted as a bare name, so a caller's
/// parameter could name any table (`x IN {t:Identifier}` with `t=traces_agg`).
fn is_identifier_placeholder(expr: &Expr) -> bool {
    let names_identifier = |sql: String| sql.to_lowercase().contains("identifier");
    match expr {
        Expr::Dictionary(fields) => fields.iter().any(|f| names_identifier(f.value.to_string())),
        // `{t:...}`, `{d:...}` and `{ts:...}` parse as ODBC literals instead.
        Expr::TypedString(typed) => names_identifier(typed.value.to_string()),
        _ => false,
    }
}

/// Collect all CTE alias names (across every `WITH` clause) lowercased.
fn collect_cte_names(statement: &Statement) -> HashSet<String> {
    struct CteCollector {
        names: HashSet<String>,
    }
    impl Visitor for CteCollector {
        type Break = ();
        fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
            let ctes = query.with.iter().flat_map(|with| &with.cte_tables);
            for cte in ctes.filter(|cte| with_expr_alias(cte).is_none()) {
                self.names.insert(cte.alias.name.value.to_lowercase());
            }
            ControlFlow::Continue(())
        }
    }
    let mut c = CteCollector {
        names: HashSet::new(),
    };
    let _ = statement.visit(&mut c);
    c.names
}

/// Source-span of an `ObjectName`'s last identifier, used to uniquely identify a
/// particular relation occurrence in the original SQL (two textually identical
/// names at different positions have different spans).
///
/// `Span::empty()` is rejected: it means "no source location", which identifies
/// nothing. Idents synthesized rather than parsed carry it — including the
/// `_v0` view names [`ViewRewriter`] builds — so treating it as a real span
/// would let one exempted operand exempt every synthesized relation too.
fn relation_name_span(name: &ObjectName) -> Option<Span> {
    match name.0.last()? {
        ObjectNamePart::Identifier(ident) if ident.span != Span::empty() => Some(ident.span),
        _ => None,
    }
}

fn is_array_join(op: &JoinOperator) -> bool {
    matches!(
        op,
        JoinOperator::ArrayJoin | JoinOperator::LeftArrayJoin | JoinOperator::InnerArrayJoin
    )
}

/// Rejection message for an `ARRAY JOIN` right-hand side that can be neither an
/// array column nor an expression over one (`UNNEST(...)`, a nested join, a
/// three-part name).
const ARRAY_JOIN_NOT_A_COLUMN: &str =
    "ARRAY JOIN must reference an array column or an expression over one";

/// A relation an `ARRAY JOIN` in the same `FROM` item can draw its array column
/// from: the left-most relation plus anything attached by a regular join.
struct ScopeRelation<'a> {
    /// What a column qualifier has to say to address it — the alias, or the bare
    /// table name when unaliased. `None` for an unaliased subquery, which no
    /// qualifier can name.
    name: Option<String>,
    /// `None` when the column set is unknown (a CTE or a subquery).
    schema: Option<&'a TableSchema>,
}

fn array_join_scope<'a>(
    twj: &TableWithJoins,
    registry: &'a TableRegistry,
) -> Vec<ScopeRelation<'a>> {
    let relations = std::iter::once(&twj.relation).chain(
        twj.joins
            .iter()
            .filter(|j| !is_array_join(&j.join_operator))
            .map(|j| &j.relation),
    );

    relations
        .map(|relation| match relation {
            TableFactor::Table {
                name, alias, args, ..
            } => {
                let table = relation_table_name(name);
                ScopeRelation {
                    name: Some(
                        alias
                            .as_ref()
                            .map_or_else(|| table.clone(), |a| a.name.value.to_lowercase()),
                    ),
                    // A name that is not allowlisted is a CTE reference — an unknown
                    // table is rejected later by `TableColumnChecker`, and
                    // `validate_cte_names` has already refused any CTE that shadows
                    // an allowlisted name. Either way its columns are not knowable.
                    schema: args
                        .is_none()
                        .then(|| registry.get_table_schema(&table))
                        .flatten(),
                }
            }
            TableFactor::Derived { alias, .. } | TableFactor::NestedJoin { alias, .. } => {
                ScopeRelation {
                    name: alias.as_ref().map(|a| a.name.value.to_lowercase()),
                    schema: None,
                }
            }
            _ => ScopeRelation {
                name: None,
                schema: None,
            },
        })
        .collect()
}

/// Establish that `column`, optionally qualified, is a column of a relation in
/// `scope`. `Err` carries the message the query is rejected with.
fn resolve_array_join_column(
    scope: &[ScopeRelation<'_>],
    qualifier: Option<&str>,
    column: &str,
    registry: &TableRegistry,
) -> Result<(), String> {
    // Unqualified, every relation in the `FROM` item can supply the column;
    // qualified, only the one the qualifier names.
    let candidates: Vec<_> = scope
        .iter()
        .filter(|r| qualifier.is_none_or(|q| r.name.as_deref() == Some(q)))
        .collect();

    // Nothing in the FROM clause answers to the qualifier, so the name is a
    // database-qualified table (`default.spans`) rather than a column.
    if let Some(qualifier) = qualifier
        && candidates.is_empty()
    {
        return Err(format!(
            "ARRAY JOIN qualifier '{qualifier}' does not name a relation in this FROM clause"
        ));
    }

    let known = |r: &&ScopeRelation| r.schema.is_some_and(|s| s.is_column_allowed(column));
    // A CTE or subquery has no knowable column set, so any identifier is
    // plausible — but never an allowlisted table name, which
    // `FROM cte ARRAY JOIN spans` would otherwise ship to ClickHouse unscoped.
    let opaque = |r: &&ScopeRelation| r.schema.is_none() && !registry.is_table_allowed(column);

    if candidates.iter().any(known) || candidates.iter().any(opaque) {
        Ok(())
    } else {
        Err(format!("Column '{column}' does not exist"))
    }
}

/// Is this relation a recorded `ARRAY JOIN` right-hand side? Callers that
/// rewrite must additionally require `args.is_none()`: a bare name there is an
/// array column and must survive verbatim, but a function call is an ordinary
/// expression that only has to be hidden from the *table allowlist*.
fn is_array_join_operand(operands: &HashSet<Span>, name: &ObjectName) -> bool {
    relation_name_span(name).is_some_and(|s| operands.contains(&s))
}

/// Collect the source spans of every relation that is the right-hand side of a
/// ClickHouse `ARRAY JOIN`. In `... ARRAY JOIN clusters AS cluster_id`, `clusters`
/// is an **array column** of the left table, not a table reference — `sqlparser`
/// nonetheless models it as a `TableFactor::Table`. We key by span so the
/// table/column visitors can recognise and skip exactly that occurrence without
/// affecting a genuine `FROM clusters` elsewhere in the query.
///
/// A recorded bare name is skipped by all three passes: it is neither checked
/// against the table allowlist nor rewritten into its `_v0` view. That is only
/// sound for an identifier positively established to be a column of a relation
/// in scope — anything else would reach ClickHouse verbatim and unscoped. Names
/// that cannot be proven to be columns are therefore rejected here rather than
/// skipped.
fn collect_array_join_operands(
    statement: &Statement,
    registry: &TableRegistry,
) -> Result<HashSet<Span>, String> {
    struct ArrayJoinCollector<'a> {
        registry: &'a TableRegistry,
        operands: HashSet<Span>,
        error: Option<String>,
    }

    impl ArrayJoinCollector<'_> {
        fn record(
            &mut self,
            scope: &[ScopeRelation<'_>],
            relation: &TableFactor,
        ) -> Result<(), String> {
            let TableFactor::Table { name, args, .. } = relation else {
                // A subquery right-hand side is a genuine relation, so it must
                // stay visible to the rewriter rather than be exempted.
                return match relation {
                    TableFactor::Derived { .. } => Ok(()),
                    _ => Err(ARRAY_JOIN_NOT_A_COLUMN.to_string()),
                };
            };
            let Some(span) = relation_name_span(name) else {
                return Err(ARRAY_JOIN_NOT_A_COLUMN.to_string());
            };
            let qualifier = match name.0.as_slice() {
                [_] => None,
                [qualifier, _] => Some(object_name_part_ident(qualifier).to_lowercase()),
                // `a.b.c` cannot be a column reference.
                _ => return Err(ARRAY_JOIN_NOT_A_COLUMN.to_string()),
            };

            // A function call is an expression over the row's columns, not a
            // relation, so there is no column to resolve. Recording it hides the
            // function name from the table allowlist and nothing else — the
            // rewriter still visits it (see `is_array_join_operand`), which is
            // what keeps `spans(1)` rejected and still scopes any table inside
            // the arguments.
            if args.is_some() {
                if qualifier.is_some() {
                    return Err(ARRAY_JOIN_NOT_A_COLUMN.to_string());
                }
            } else {
                resolve_array_join_column(
                    scope,
                    qualifier.as_deref(),
                    &relation_table_name(name),
                    self.registry,
                )?;
            }
            self.operands.insert(span);
            Ok(())
        }
    }

    impl Visitor for ArrayJoinCollector<'_> {
        type Break = ();
        fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<()> {
            for twj in &select.from {
                if !twj.joins.iter().any(|j| is_array_join(&j.join_operator)) {
                    continue;
                }
                let scope = array_join_scope(twj, self.registry);
                for join in &twj.joins {
                    if !is_array_join(&join.join_operator) {
                        continue;
                    }
                    if let Err(e) = self.record(&scope, &join.relation) {
                        self.error = Some(e);
                        return ControlFlow::Break(());
                    }
                }
            }
            ControlFlow::Continue(())
        }
    }

    let mut c = ArrayJoinCollector {
        registry,
        operands: HashSet::new(),
        error: None,
    };
    let _ = statement.visit(&mut c);
    match c.error {
        Some(e) => Err(e),
        None => Ok(c.operands),
    }
}

/// Breaks on a query, at any level, whose body is not a read.
struct WriteBodyScanner;

impl Visitor for WriteBodyScanner {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
        if is_read_body(&query.body) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    }
}

/// `SetExpr::Query` bodies are visited as queries of their own.
fn is_read_body(body: &SetExpr) -> bool {
    match body {
        SetExpr::Select(_) | SetExpr::Query(_) | SetExpr::Values(_) => true,
        SetExpr::SetOperation { left, right, .. } => is_read_body(left) && is_read_body(right),
        _ => false,
    }
}

#[derive(Default)]
struct BlockedScanner<'a> {
    blocked: Option<String>,
    /// Set only on the rewritten statement: the answer keys the `signal()` rewrite used, whose
    /// lookups (`signal::answer_lookup`) pass. A user-written one is caught before the rewrite.
    answer_keys: Option<&'a HashSet<String>>,
}

impl Visitor for BlockedScanner<'_> {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        if let Expr::Function(f) = expr {
            let name = relation_table_name(&f.name);
            let answer_lookup = name == "dictgetornull"
                && self
                    .answer_keys
                    .is_some_and(|keys| signal::is_answer_lookup(f, keys));
            if is_blocked_call(&name) && !answer_lookup {
                self.blocked = Some(name);
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<()> {
        let table = relation_table_name(name);
        if is_blocked_function(&table) {
            self.blocked = Some(table);
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    /// `ARRAY JOIN currentRoles() AS r` is a call, but parses as a relation.
    fn pre_visit_table_factor(&mut self, table_factor: &TableFactor) -> ControlFlow<()> {
        if let TableFactor::Table {
            name,
            args: Some(_),
            ..
        }
        | TableFactor::Function { name, .. } = table_factor
        {
            let name = relation_table_name(name);
            if is_blocked_call(&name) {
                self.blocked = Some(name);
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

struct TableColumnChecker<'a> {
    registry: &'a TableRegistry,
    cte_names: &'a HashSet<String>,
    array_join_operands: &'a HashSet<Span>,
    tables: BTreeSet<String>,
    error: Option<String>,
}

impl Visitor for TableColumnChecker<'_> {
    type Break = ();

    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<()> {
        // An ARRAY JOIN right-hand side is an array column of a relation in
        // scope, or a function over one — either way not a table reference, so
        // don't validate its name against the table allowlist.
        if is_array_join_operand(self.array_join_operands, name) {
            return ControlFlow::Continue(());
        }
        if is_cte_reference(name, self.cte_names) {
            return ControlFlow::Continue(());
        }
        let table = relation_table_name(name);
        let in_default_db = match name.0.as_slice() {
            [_] => true,
            [db, _] => object_name_part_ident(db).eq_ignore_ascii_case("default"),
            _ => false,
        };
        // The allowlist is of `default` tables; `pg.users` or `system.tables` is
        // a different table even when its last part matches an allowlisted name.
        if !in_default_db || !self.registry.is_table_allowed(&table) {
            self.error = Some(format!("Table '{name}' is not allowed"));
            return ControlFlow::Break(());
        }
        self.tables.insert(table);
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table_factor: &TableFactor) -> ControlFlow<()> {
        // `cte(...)` is a table function call, which the CTE rename does not touch.
        if let TableFactor::Table {
            name,
            args: Some(_),
            ..
        } = table_factor
            && is_cte_reference(name, self.cte_names)
        {
            self.error = Some(format!("Table function '{name}' is not allowed"));
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        // ClickHouse parsing never yields this target, and the rewriter would not scope it.
        if let Expr::In {
            target: InTarget::Table { name, .. },
            ..
        } = expr
        {
            self.error = Some(format!("Table '{name}' is not allowed"));
            return ControlFlow::Break(());
        }
        if is_identifier_placeholder(expr) {
            self.error = Some("Identifier query parameters are not allowed".to_string());
            return ControlFlow::Break(());
        }
        if is_malformed_in_function(expr) {
            self.error = Some(IN_FUNCTION_ARGUMENTS.to_string());
            return ControlFlow::Break(());
        }
        if let Some(set) = in_set_operand(expr) {
            let names_cte = matches!(set, Expr::Identifier(ident)
                if self.cte_names.contains(&ident.value.to_lowercase()));
            if !names_cte && !is_in_set(set) {
                self.error = Some(format!(
                    "IN must be followed by a list of values or a subquery, not the name '{set}'"
                ));
                return ControlFlow::Break(());
            }
        }

        let (qualifier, column) = match expr {
            Expr::Identifier(ident) => (None, ident.value.clone()),
            Expr::CompoundIdentifier(parts) if !parts.is_empty() => {
                let column = parts.last().unwrap().value.clone();
                let qualifier = if parts.len() >= 2 {
                    Some(parts[parts.len() - 2].value.clone())
                } else {
                    None
                };
                (qualifier, column)
            }
            _ => return ControlFlow::Continue(()),
        };

        if column.is_empty() {
            return ControlFlow::Continue(());
        }

        // project_id is never allowed in user queries.
        if column.to_lowercase() == "project_id" {
            self.error = Some("Column 'project_id' does not exist".to_string());
            return ControlFlow::Break(());
        }

        // If the column has a table qualifier that resolves to a known table,
        // validate it against that table's schema.
        if let Some(qualifier) = qualifier {
            if let Some(schema) = self.registry.get_table_schema(&qualifier) {
                if !schema.is_column_allowed(&column) {
                    self.error = Some(format!("Column '{column}' does not exist"));
                    return ControlFlow::Break(());
                }
            }
        }

        ControlFlow::Continue(())
    }
}

/// Post-rewrite verifier, run on the re-parsed statement ClickHouse executes.
/// Every relation must be a view of a validated table whose first argument is
/// this project's id, or a renamed CTE. It identifies `ARRAY JOIN` right-hand
/// sides by position in the tree, not by span, so a synthesized node can't
/// borrow a user span to escape.
struct PostRewriteChecker<'a> {
    project_id: &'a str,
    views: HashSet<String>,
    /// Addresses of the `ARRAY JOIN` right-hand sides seen so far. ClickHouse
    /// reads those as expressions (an unknown name is `UNKNOWN_IDENTIFIER`, a
    /// table function `UNKNOWN_FUNCTION`), never as tables; their children are
    /// still visited.
    array_join_operands: HashSet<*const TableFactor>,
    error: Option<String>,
}

impl PostRewriteChecker<'_> {
    fn is_scoped_view(&self, name: &ObjectName, args: &TableFunctionArgs) -> bool {
        let [ObjectNamePart::Identifier(view)] = name.0.as_slice() else {
            return false;
        };
        if view.quote_style.is_some() || !self.views.contains(&view.value) {
            return false;
        }
        matches!(
            args.args.first(),
            Some(FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::BinaryOp {
                left,
                op: BinaryOperator::Eq,
                right,
            }))) if matches!(left.as_ref(), Expr::Identifier(i)
                    if i.quote_style.is_none() && i.value == "project_id")
                && matches!(right.as_ref(), Expr::Value(ValueWithSpan {
                    value: Value::SingleQuotedString(p),
                    ..
                }) if p == self.project_id)
        )
    }

    fn fail(&mut self, relation: &impl std::fmt::Display) -> ControlFlow<()> {
        self.error = Some(format!(
            "Internal validation error: table '{relation}' was not project-scoped"
        ));
        ControlFlow::Break(())
    }
}

impl Visitor for PostRewriteChecker<'_> {
    type Break = ();

    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<()> {
        for join in select.from.iter().flat_map(|twj| &twj.joins) {
            if is_array_join(&join.join_operator) {
                self.array_join_operands
                    .insert(std::ptr::from_ref(&join.relation));
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table_factor: &TableFactor) -> ControlFlow<()> {
        if self
            .array_join_operands
            .contains(&std::ptr::from_ref(table_factor))
        {
            return ControlFlow::Continue(());
        }
        match table_factor {
            TableFactor::Table {
                name,
                args: Some(args),
                ..
            } if self.is_scoped_view(name, args) => ControlFlow::Continue(()),
            TableFactor::Table {
                name, args: None, ..
            } if matches!(name.0.as_slice(), [ObjectNamePart::Identifier(cte)]
                    if cte.value.starts_with(CTE_PREFIX)) =>
            {
                ControlFlow::Continue(())
            }
            TableFactor::Table { name, .. } => self.fail(name),
            TableFactor::Derived { .. } | TableFactor::NestedJoin { .. } => {
                ControlFlow::Continue(())
            }
            other => self.fail(other),
        }
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        let renamed_cte =
            |set: &Expr| matches!(set, Expr::Identifier(i) if i.value.starts_with(CTE_PREFIX));
        if is_malformed_in_function(expr) {
            self.error = Some(IN_FUNCTION_ARGUMENTS.to_string());
            return ControlFlow::Break(());
        }
        if let Some(set) = in_set_operand(expr)
            && !is_in_set(set)
            && !renamed_cte(set)
        {
            self.error = Some(format!(
                "Internal validation error: IN operand '{set}' was not rewritten"
            ));
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    }
}

/// Rewrites each `signal(question, type)` call into its saved-answer lookup
/// (`signal::answer_lookup`), keyed by the project's answer key for the question and the trace
/// id of the query it is in. Runs after `signal::find_analysis` checked where the calls are,
/// and before `ViewRewriter`, while `traces` still has its written name.
struct SignalRewriter {
    answers: &'static AnswerSecret,
    project_id: Uuid,
    /// Every answer key used: the post-rewrite scan lets only these lookups through.
    answer_keys: HashSet<String>,
    /// One entry per enclosing query.
    scopes: Vec<SignalScope>,
    error: Option<String>,
}

struct SignalScope {
    /// The qualifier of the query's `traces` relation, when that is its only relation.
    qualifier: Option<Ident>,
    /// The query looks up an answer.
    rewrote: bool,
}

/// Ends the `ORDER BY` of a query that looks up answers and has a `LIMIT` with the trace id,
/// so the limit picks the same traces every time it runs: a SQL analysis analyzes the traces
/// its selection picks, and the user's query must read those back.
fn order_by_trace_id(query: &mut Query, qualifier: &Ident) {
    if query.limit_clause.is_none() {
        return;
    }
    let trace_id = OrderByExpr {
        expr: Expr::CompoundIdentifier(vec![qualifier.clone(), Ident::new("id")]),
        options: OrderByOptions {
            sort: None,
            nulls_first: None,
        },
        with_fill: None,
    };
    match &mut query.order_by {
        Some(OrderBy {
            kind: OrderByKind::Expressions(exprs),
            ..
        }) => exprs.push(trace_id),
        // `ORDER BY ALL` takes no more keys.
        Some(_) => {}
        None => {
            query.order_by = Some(OrderBy {
                kind: OrderByKind::Expressions(vec![trace_id]),
                interpolate: None,
            })
        }
    }
}

/// Names each column that has a `signal()` call and no alias after its SQL text as written,
/// the name ClickHouse gives an unaliased expression. Without it the column would be named
/// after the rewritten lookup, answer key included. Runs on every query level before its calls
/// are rewritten: an outer `SELECT *` shows a subquery's names.
fn alias_signal_columns(body: &mut SetExpr) {
    match body {
        SetExpr::Select(select) => {
            for item in &mut select.projection {
                if let SelectItem::UnnamedExpr(expr) = item
                    && signal::count_calls(expr) > 0
                {
                    let alias = Ident::with_quote('`', signal::column_name(expr));
                    *item = SelectItem::ExprWithAlias {
                        expr: expr.clone(),
                        alias,
                    };
                }
            }
        }
        SetExpr::SetOperation { left, right, .. } => {
            alias_signal_columns(left);
            alias_signal_columns(right);
        }
        _ => {}
    }
}

impl VisitorMut for SignalRewriter {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        self.scopes.push(SignalScope {
            qualifier: signal::traces_qualifier(query),
            rewrote: false,
        });
        alias_signal_columns(&mut query.body);
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        if let Some(SignalScope {
            qualifier: Some(qualifier),
            rewrote: true,
        }) = self.scopes.pop()
        {
            order_by_trace_id(query, &qualifier);
        }
        ControlFlow::Continue(())
    }

    fn post_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<()> {
        let Expr::Function(f) = expr else {
            return ControlFlow::Continue(());
        };
        let Some(lookup) = signal::lookup_of(f) else {
            return ControlFlow::Continue(());
        };
        let Some(SignalScope {
            qualifier: Some(qualifier),
            rewrote,
        }) = self.scopes.last_mut()
        else {
            self.error = Some(
                "signal() can only be used in a query that reads FROM traces, with no joins"
                    .to_string(),
            );
            return ControlFlow::Break(());
        };
        *rewrote = true;
        let question = match signal::parse_call(f) {
            Ok(question) => question,
            Err(e) => {
                self.error = Some(e);
                return ControlFlow::Break(());
            }
        };
        let trace_id = Expr::CompoundIdentifier(vec![qualifier.clone(), Ident::new("id")]);
        let answer_key = self.answers.key(self.project_id, &question);
        *expr = signal::answer_lookup(lookup, &question, &answer_key, trace_id);
        self.answer_keys.insert(answer_key);
        ControlFlow::Continue(())
    }
}

struct ViewRewriter<'a> {
    registry: &'a TableRegistry,
    project_id: &'a str,
    /// JSON `AccessPolicy` literal for the views that take one.
    policy: &'a str,
    cte_names: HashSet<String>,
    array_join_operands: &'a HashSet<Span>,
    where_stack: Vec<Option<Expr>>,
    error: Option<String>,
}

impl VisitorMut for ViewRewriter<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        let ctes = query.with.iter_mut().flat_map(|with| &mut with.cte_tables);
        // An expression alias is referenced by its written name, never as a table.
        for cte in ctes.filter(|cte| with_expr_alias(cte).is_none()) {
            cte.alias.name = cte_ident(&cte.alias.name.value);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<()> {
        // Validation admits only a CTE name as a lone IN operand.
        if let Some(Expr::Identifier(ident)) = in_set_operand_mut(expr)
            && self.cte_names.contains(&ident.value.to_lowercase())
        {
            *ident = cte_ident(&ident.value);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_select(&mut self, select: &mut Select) -> ControlFlow<()> {
        self.where_stack.push(select.selection.clone());
        ControlFlow::Continue(())
    }

    fn post_visit_select(&mut self, _select: &mut Select) -> ControlFlow<()> {
        self.where_stack.pop();
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, table_factor: &mut TableFactor) -> ControlFlow<()> {
        if let TableFactor::Table {
            name, alias, args, ..
        } = table_factor
        {
            // An ARRAY JOIN array column is not a table reference — leave it
            // exactly as written. (sqlparser models it as a
            // `TableFactor::Table`, so without this guard we'd rewrite e.g.
            // `ARRAY JOIN clusters` into `clusters_v0(...)`.) A function operand
            // deliberately falls through instead: that is what keeps
            // `ARRAY JOIN spans(1)` rejected below.
            if args.is_none() && is_array_join_operand(self.array_join_operands, name) {
                return ControlFlow::Continue(());
            }

            let table_name = relation_table_name(name);

            // An allowlisted table name presented as a table function (e.g.
            // `FROM spans(...)`) must not slip through unrewritten — reject it
            // rather than leave a bare, unscoped relation behind.
            if args.is_some() {
                if !self.cte_names.contains(&table_name)
                    && self.registry.is_table_allowed(&table_name)
                {
                    self.error = Some(format!(
                        "Table '{table_name}' cannot be used as a table function"
                    ));
                    return ControlFlow::Break(());
                }
                // Don't rewrite something that is already a table function.
                return ControlFlow::Continue(());
            }

            if is_cte_reference(name, &self.cte_names) {
                // Keep the name as written as the alias, so `cte.col` qualifiers
                // still resolve.
                if alias.is_none() {
                    *alias = Some(TableAlias {
                        name: Ident::new(object_name_part_ident(&name.0[0])),
                        columns: vec![],
                        explicit: true,
                        at: None,
                    });
                }
                *name = ObjectName(vec![ObjectNamePart::Identifier(cte_ident(&table_name))]);
                return ControlFlow::Continue(());
            }

            // Non-allowlisted tables are rejected earlier in validation; here we
            // just leave them alone.
            if !self.registry.is_table_allowed(&table_name) {
                return ControlFlow::Continue(());
            }

            // The default alias keeps the name as written, so `evaluation_trials.col`
            // qualifiers resolve; only the view is picked by the source table.
            let source = source_table(&table_name);
            let alias_ident = alias
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_else(|| Ident::new(table_name.clone()));

            *name = ObjectName(vec![ObjectNamePart::Identifier(Ident::new(view_name(
                &table_name,
            )))]);
            let mut view_args = vec![named_arg("project_id", string_expr(self.project_id))];
            if takes_policy(source) {
                view_args.push(named_arg("policy", string_expr(self.policy)));
            }
            // `traces_v1` and `evaluation_datapoints_v0` are parameterized by
            // start_time bounds; derive them from the enclosing WHERE so the view
            // narrows its scan. Columns are matched against this relation's alias
            // (or the bare table name) so a joined table's `start_time` is not
            // confused for the traces one. `where_stack` only ever carries the
            // enclosing SELECT's WHERE (see `pre_visit_select`), so
            // post-aggregation HAVING predicates are intentionally excluded —
            // they can't be pushed to a pre-scan PREWHERE anyway.
            let where_clause = self.where_stack.last().and_then(|w| w.as_ref());
            if source == TRACES_TABLE
                || source == TRAJECTORIES_TABLE
                || source == TRAJECTORY_MESSAGES_TABLE
            {
                let (min_expr, max_expr) = traces_time_bound_args(where_clause, &alias_ident.value);
                view_args.push(named_arg("min_start_time", min_expr));
                view_args.push(named_arg("max_start_time", max_expr));
                if source == TRAJECTORY_MESSAGES_TABLE {
                    view_args.push(named_arg(
                        "roles",
                        scalar_ids_arg(where_clause, &alias_ident.value, "role", "toString"),
                    ));
                }
            } else if source == EVALUATION_DATAPOINTS_TABLE {
                // Same bounds derivation as traces — the view exposes the trace's
                // `start_time`.
                let (min_expr, max_expr) = traces_time_bound_args(where_clause, &alias_ident.value);
                view_args.push(named_arg(
                    "eval_ids",
                    scalar_ids_arg(where_clause, &alias_ident.value, "evaluation_id", "toUUID"),
                ));
                view_args.push(named_arg("min_start_time", min_expr));
                view_args.push(named_arg("max_start_time", max_expr));
            } else if source == SIGNAL_EVENTS_TABLE
                || source == SIGNAL_EVENTS_ALL_TABLE
                || source == EVENT_CLUSTERS_ALL_TABLE
                || source == CLUSTERS_TABLE
            {
                view_args.push(named_arg(
                    "signal_ids",
                    scalar_ids_arg(where_clause, &alias_ident.value, "signal_id", "toUUID"),
                ));
                if source == SIGNAL_EVENTS_TABLE {
                    view_args.push(named_arg(
                        "cluster_ids",
                        cluster_ids_arg(where_clause, &alias_ident.value),
                    ));
                }
            }
            *args = Some(TableFunctionArgs {
                args: view_args,
                settings: None,
            });
            *alias = Some(TableAlias {
                name: alias_ident,
                columns: vec![],
                explicit: true,
                at: None,
            });
        }
        ControlFlow::Continue(())
    }
}

/// Which trace time column a WHERE predicate constrains. `start_time` bounds the
/// start_time column directly; because `end_time >= start_time` always holds, an
/// UPPER bound on `end_time` is also an upper bound on `start_time` (a LOWER
/// bound on `end_time` says nothing about start_time, so it is ignored).
#[derive(Clone, Copy, PartialEq)]
enum TimeCol {
    Start,
    End,
}

/// Peel `Expr::Nested` (parenthesization) so the shape underneath can be matched.
fn deparen(expr: &Expr) -> &Expr {
    match expr {
        Expr::Nested(inner) => deparen(inner),
        other => other,
    }
}

fn deparen_mut(expr: &mut Expr) -> &mut Expr {
    match expr {
        Expr::Nested(inner) => deparen_mut(inner),
        other => other,
    }
}

/// True if the expression reads row data: a table column (bare or qualified
/// identifier) or any subquery. View-function arguments are scalar constants
/// evaluated once at the call site, so a comparison whose value side reads rows
/// (e.g. `start_time > other_col`) can't be pushed to a bound and is skipped.
/// A subquery must never be hoisted: it is printed and re-parsed into the view
/// arguments, and a table inside it once reached ClickHouse unscoped
/// (`start_time > (SELECT … FROM spans)`, LAM-2619).
fn reads_row_data(expr: &Expr) -> bool {
    struct ColScanner {
        found: bool,
        // Depth of enclosing `{name:Type}` placeholder dictionaries. Their inner
        // `Type` identifier is not a column reference, so identifiers found while
        // this is non-zero are ignored.
        placeholder_depth: usize,
    }
    impl Visitor for ColScanner {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            match expr {
                // A `{name:Type}` bind placeholder parses as a Dictionary; it is a
                // scalar evaluated once at the call site, not a per-row column.
                Expr::Dictionary(_) => self.placeholder_depth += 1,
                Expr::Identifier(_) | Expr::CompoundIdentifier(_)
                    if self.placeholder_depth == 0 =>
                {
                    self.found = true;
                    return ControlFlow::Break(());
                }
                _ => {}
            }
            ControlFlow::Continue(())
        }
        fn post_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            if matches!(expr, Expr::Dictionary(_)) {
                self.placeholder_depth -= 1;
            }
            ControlFlow::Continue(())
        }
        fn pre_visit_query(&mut self, _query: &Query) -> ControlFlow<()> {
            self.found = true;
            ControlFlow::Break(())
        }
    }
    let mut s = ColScanner {
        found: false,
        placeholder_depth: 0,
    };
    let _ = expr.visit(&mut s);
    s.found
}

/// If `expr` is `start_time` / `end_time` (bare or qualified by `alias`), or a
/// supported date-truncation function wrapping one of them, return which column
/// it is plus the truncation bucket width (for widening equality/upper bounds).
fn classify_time_expr(expr: &Expr, alias: &str) -> Option<(TimeCol, Option<&'static str>)> {
    match deparen(expr) {
        Expr::Identifier(ident) => time_col_from_name(&ident.value).map(|c| (c, None)),
        Expr::CompoundIdentifier(parts) if !parts.is_empty() => {
            let col = &parts[parts.len() - 1].value;
            // A qualifier that names a different relation must not be treated as
            // a traces column (avoids applying a joined table's start_time to
            // the traces bounds). An unqualified column is accepted best-effort.
            if parts.len() >= 2
                && parts[parts.len() - 2].value.to_lowercase() != alias.to_lowercase()
            {
                return None;
            }
            time_col_from_name(col).map(|c| (c, None))
        }
        Expr::Function(f) => {
            let func = relation_table_name(&f.name);
            let width = bucket_width_interval(&func)?;
            let args = match &f.args {
                FunctionArguments::List(list) => &list.args,
                _ => return None,
            };
            // Only single-argument truncations `f(<col>)` — `toStartOfInterval`
            // and friends take extra args and are left to the broad default.
            if args.len() != 1 {
                return None;
            }
            let inner = match &args[0] {
                FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => e,
                _ => return None,
            };
            match classify_time_expr(inner, alias) {
                Some((col, None)) => Some((col, Some(width))),
                _ => None,
            }
        }
        _ => None,
    }
}

fn time_col_from_name(name: &str) -> Option<TimeCol> {
    match name.to_lowercase().as_str() {
        "start_time" => Some(TimeCol::Start),
        "end_time" => Some(TimeCol::End),
        _ => None,
    }
}

/// Match the UTC time columns so string bounds use the same timezone as the
/// original filter and all candidates share a type for `least` / `greatest`.
fn to_dt64(value_sql: &str) -> String {
    format!("toDateTime64({value_sql}, 9, 'UTC')")
}

/// Lower/upper start_time bound candidates (as ClickHouse scalar-expression
/// strings) extracted from a subtree. Each is a value every row matching that
/// subtree is guaranteed to respect, or `None` when the subtree gives no bound.
type Bounds = (Option<String>, Option<String>);

/// Analyze a single comparison `left OP right` for a start_time bound.
fn analyze_comparison(left: &Expr, op: &BinaryOperator, right: &Expr, alias: &str) -> Bounds {
    // Identify which side is the (possibly truncated) time column; the other is
    // the value. Flip the operator when the column is on the right.
    let (kind, bucket, value, op) = match classify_time_expr(left, alias) {
        Some((k, b)) => (k, b, deparen(right), op.clone()),
        None => match classify_time_expr(right, alias) {
            Some((k, b)) => (k, b, deparen(left), flip_op(op)),
            None => return (None, None),
        },
    };

    if reads_row_data(value) {
        return (None, None);
    }
    let value_wrapped = to_dt64(&value.to_string());
    // A truncation bucket's real upper edge is value + bucket width; widening is
    // always safe (it can only enlarge the scanned range → underfilter).
    let upper_value = match bucket {
        Some(width) => format!("({value_wrapped} + {width})"),
        None => value_wrapped.clone(),
    };

    match (kind, op) {
        // start_time lower bounds.
        (TimeCol::Start, BinaryOperator::Gt | BinaryOperator::GtEq) => (Some(value_wrapped), None),
        // start_time upper bounds.
        (TimeCol::Start, BinaryOperator::Lt | BinaryOperator::LtEq) => (None, Some(upper_value)),
        // start_time equality bounds both ends.
        (TimeCol::Start, BinaryOperator::Eq) => (Some(value_wrapped), Some(upper_value)),
        // end_time only ever contributes an upper bound on start_time.
        (TimeCol::End, BinaryOperator::Lt | BinaryOperator::LtEq | BinaryOperator::Eq) => {
            (None, Some(upper_value))
        }
        _ => (None, None),
    }
}

/// Analyze `col BETWEEN low AND high` for a start_time bound.
fn analyze_between(expr: &Expr, low: &Expr, high: &Expr, negated: bool, alias: &str) -> Bounds {
    if negated {
        return (None, None);
    }
    let Some((kind, bucket)) = classify_time_expr(expr, alias) else {
        return (None, None);
    };
    let (low, high) = (deparen(low), deparen(high));
    if reads_row_data(low) || reads_row_data(high) {
        return (None, None);
    }
    let high_wrapped = to_dt64(&high.to_string());
    let upper = match bucket {
        Some(width) => format!("({high_wrapped} + {width})"),
        None => high_wrapped,
    };
    match kind {
        TimeCol::Start => (Some(to_dt64(&low.to_string())), Some(upper)),
        // end_time BETWEEN — only the high side bounds start_time (from above).
        TimeCol::End => (None, Some(upper)),
    }
}

fn flip_op(op: &BinaryOperator) -> BinaryOperator {
    match op {
        BinaryOperator::Gt => BinaryOperator::Lt,
        BinaryOperator::GtEq => BinaryOperator::LtEq,
        BinaryOperator::Lt => BinaryOperator::Gt,
        BinaryOperator::LtEq => BinaryOperator::GtEq,
        other => other.clone(),
    }
}

/// Recursively derive start_time bounds from a WHERE subtree with proper
/// boolean semantics: under `AND` every branch's bound holds (take the tightest
/// — `greatest` of lowers, `least` of uppers); under `OR` a bound holds only if
/// *both* branches supply one (take the loosest — `least` of lowers, `greatest`
/// of uppers). A branch with no bound makes the whole `OR` unbounded on that
/// side, which is what prevents `start_time > X OR unrelated = 1` from wrongly
/// dropping the unrelated rows.
fn extract_bounds(expr: &Expr, alias: &str) -> Bounds {
    match deparen(expr) {
        Expr::BinaryOp { left, op, right } => match op {
            BinaryOperator::And => combine(
                extract_bounds(left, alias),
                extract_bounds(right, alias),
                true,
            ),
            BinaryOperator::Or => combine(
                extract_bounds(left, alias),
                extract_bounds(right, alias),
                false,
            ),
            BinaryOperator::Eq
            | BinaryOperator::Gt
            | BinaryOperator::GtEq
            | BinaryOperator::Lt
            | BinaryOperator::LtEq => analyze_comparison(left, op, right, alias),
            _ => (None, None),
        },
        Expr::Between {
            expr,
            negated,
            low,
            high,
        } => analyze_between(expr, low, high, *negated, alias),
        _ => (None, None),
    }
}

fn combine(a: Bounds, b: Bounds, is_and: bool) -> Bounds {
    // AND: tightest valid bound (max lower / min upper).
    // OR: loosest, and only when BOTH branches bound that side.
    let lower = merge(a.0, b.0, is_and, /*lower=*/ true);
    let upper = merge(a.1, b.1, is_and, /*lower=*/ false);
    (lower, upper)
}

fn merge(a: Option<String>, b: Option<String>, is_and: bool, lower: bool) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => {
            // AND-lower / OR-upper want the larger → greatest; the other two the
            // smaller → least.
            let want_greatest = is_and == lower;
            let func = if want_greatest { "greatest" } else { "least" };
            Some(format!("{func}({x}, {y})"))
        }
        (Some(x), None) | (None, Some(x)) if is_and => Some(x),
        _ => None,
    }
}

/// Build the `min_start_time` / `max_start_time` argument expressions for a
/// `traces_v1(...)`, `trajectories_v0(...)` or `trajectory_messages_v0(...)` call from the enclosing WHERE clause. Derived bounds are
/// padded ±[`START_TIME_PADDING`]; missing bounds fall back to the broad epoch
/// defaults so every trace stays visible.
fn traces_time_bound_args(where_clause: Option<&Expr>, alias: &str) -> (Expr, Expr) {
    let (lower, upper) = where_clause
        .map(|w| extract_bounds(w, alias))
        .unwrap_or((None, None));

    let min_sql = match lower {
        Some(l) => format!("{l} - {START_TIME_PADDING}"),
        None => to_dt64(&format!("'{DEFAULT_MIN_START_TIME}'")),
    };
    let max_sql = match upper {
        Some(u) => format!("{u} + {START_TIME_PADDING}"),
        None => to_dt64(&format!("'{DEFAULT_MAX_START_TIME}'")),
    };

    // ClickHouse reparses view arguments from text using the declared parameter
    // type. Use decimal epoch seconds (including a fractional digit) to avoid
    // both timezone conversion and ambiguous integer timestamp units. Round
    // outward to whole seconds so pruning cannot exclude matching rows.
    let view_arg = |bound: &str, round: &str| {
        parse_ch_expr(&format!(
            "toDecimalString({round}(toDecimal128(toUnixTimestamp64Nano({bound}), 9) / 1000000000), 1)"
        ))
    };
    let min_expr =
        view_arg(&min_sql, "floor").unwrap_or_else(|_| string_expr(DEFAULT_MIN_START_TIME));
    let max_expr =
        view_arg(&max_sql, "ceil").unwrap_or_else(|_| string_expr(DEFAULT_MAX_START_TIME));
    (min_expr, max_expr)
}

/// Values a WHERE subtree restricts a scalar column to. `None` widens to every
/// value, so it is always the safe answer: it costs speed, never rows. Shared
/// by `evaluation_id` (`eval_ids`), `signal_id` (`signal_ids`) and the
/// trajectory messages' `role` (`roles`).
type ScalarIds = Option<Vec<Expr>>;

/// A qualifier naming another relation is rejected so a joined table's column
/// isn't mistaken for this one; unqualified is accepted best-effort, as in
/// [`classify_time_expr`].
fn is_named_scalar_column(expr: &Expr, alias: &str, column: &str) -> bool {
    match deparen(expr) {
        Expr::Identifier(ident) => ident.value.eq_ignore_ascii_case(column),
        Expr::CompoundIdentifier(parts) if !parts.is_empty() => {
            if parts.len() >= 2
                && parts[parts.len() - 2].value.to_lowercase() != alias.to_lowercase()
            {
                return false;
            }
            parts[parts.len() - 1].value.eq_ignore_ascii_case(column)
        }
        _ => false,
    }
}

/// Same boolean semantics as [`extract_bounds`]: under `AND` either branch's
/// restriction holds, under `OR` only if *both* supply it — which is what stops
/// `evaluation_id = X OR index > 5` from dropping the `index > 5` rows. `leaf`
/// answers for every other node.
fn fold_ids(expr: &Expr, leaf: &dyn Fn(&Expr) -> ScalarIds) -> ScalarIds {
    match deparen(expr) {
        Expr::BinaryOp {
            left,
            op: BinaryOperator::And,
            right,
        } => match (fold_ids(left, leaf), fold_ids(right, leaf)) {
            // Narrower side, not a true intersection: comparing value
            // expressions is unreliable and a superset only costs scan work.
            (Some(a), Some(b)) => Some(if a.len() <= b.len() { a } else { b }),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        },
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Or,
            right,
        } => match (fold_ids(left, leaf), fold_ids(right, leaf)) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                Some(a)
            }
            _ => None,
        },
        other => leaf(other),
    }
}

fn extract_scalar_ids(expr: &Expr, alias: &str, column: &str) -> ScalarIds {
    fold_ids(expr, &|e| scalar_ids_leaf(e, alias, column))
}

/// `column = value` or `column IN (...)`.
fn scalar_ids_leaf(expr: &Expr, alias: &str, column: &str) -> ScalarIds {
    match expr {
        Expr::BinaryOp {
            left,
            op: BinaryOperator::Eq,
            right,
        } => {
            let value = if is_named_scalar_column(left, alias, column) {
                deparen(right)
            } else if is_named_scalar_column(right, alias, column) {
                deparen(left)
            } else {
                return None;
            };
            // View args are scalars evaluated once at the call site, so a
            // per-row column can't be hoisted into one.
            if reads_row_data(value) {
                return None;
            }
            Some(vec![value.clone()])
        }
        Expr::In {
            expr: col,
            target: InTarget::List(list),
            negated,
            ..
        } => {
            // `NOT IN` does not narrow.
            if *negated || list.is_empty() || !is_named_scalar_column(col, alias, column) {
                return None;
            }
            if list.iter().any(reads_row_data) {
                return None;
            }
            Some(list.iter().map(deparen).cloned().collect())
        }
        _ => None,
    }
}

/// `signal_events` array columns of cluster ids, each a membership plus its
/// ancestors, so containing `x` means "the event is in `x` or below it".
const CLUSTER_ARRAY_COLUMNS: [&str; 2] = ["clusters", "leaf_clusters"];

/// `has(<cluster array>, x)` or `hasAny(<cluster array>, [x, ...])`. Anything
/// else (`NOT`, `= 0`, `hasAll`, a subquery or per-row value) widens.
fn cluster_ids_leaf(expr: &Expr, alias: &str) -> ScalarIds {
    let Expr::Function(f) = expr else {
        return None;
    };
    let FunctionArguments::List(list) = &f.args else {
        return None;
    };
    let [
        FunctionArg::Unnamed(FunctionArgExpr::Expr(col)),
        FunctionArg::Unnamed(FunctionArgExpr::Expr(value)),
    ] = list.args.as_slice()
    else {
        return None;
    };
    if !CLUSTER_ARRAY_COLUMNS
        .iter()
        .any(|c| is_named_scalar_column(col, alias, c))
    {
        return None;
    }
    let value = deparen(value);
    match relation_table_name(&f.name).as_str() {
        "has" if !reads_row_data(value) => Some(vec![value.clone()]),
        "hasany" => match value {
            Expr::Array(arr) if !arr.elem.is_empty() && !arr.elem.iter().any(reads_row_data) => {
                Some(arr.elem.iter().map(deparen).cloned().collect())
            }
            v if is_array_placeholder(v) => Some(vec![v.clone()]),
            _ => None,
        },
        _ => None,
    }
}

/// `signal_events_v0`'s `cluster_ids` (migration 96): the clusters the WHERE restricts
/// `clusters` / `leaf_clusters` to, or the empty "no filter" sentinel.
fn cluster_ids_arg(where_clause: Option<&Expr>, alias: &str) -> Expr {
    ids_arg(
        where_clause
            .and_then(|w| fold_ids(w, &|e| cluster_ids_leaf(e, alias)))
            .unwrap_or_default(),
        "toUUID",
    )
}

/// A `{name: Array(...)}` bind is already an array, so wrapping it in the cast
/// would yield e.g. `toUUID(<array>)`, which ClickHouse rejects.
fn is_array_placeholder(expr: &Expr) -> bool {
    let Expr::Dictionary(fields) = deparen(expr) else {
        return false;
    };
    matches!(
        fields.first().map(|f| f.value.as_ref()),
        Some(Expr::Function(f)) if relation_table_name(&f.name) == "array"
    )
}

/// The empty array is the view's "no filter" sentinel for `column`, so a WHERE
/// we cannot narrow safely degrades to the unoptimized scan. `cast` turns each
/// value into the view parameter's element type (`toUUID`, `toString`).
fn scalar_ids_arg(where_clause: Option<&Expr>, alias: &str, column: &str, cast: &str) -> Expr {
    ids_arg(
        where_clause
            .and_then(|w| extract_scalar_ids(w, alias, column))
            .unwrap_or_default(),
        cast,
    )
}

/// The array view argument for `ids`, each wrapped in `cast`; empty means "no filter".
fn ids_arg(ids: Vec<Expr>, cast: &str) -> Expr {
    // A lone array bind *is* the view argument. Mixed array+scalar sets can't be
    // concatenated here, so widen.
    if ids.iter().any(is_array_placeholder) {
        if let [id] = ids.as_slice() {
            return id.clone();
        }
        return Expr::Array(sqlparser::ast::Array {
            elem: vec![],
            named: false,
        });
    }
    // Cast so a literal or placeholder matches the view's array parameter.
    Expr::Array(sqlparser::ast::Array {
        elem: ids
            .into_iter()
            .map(|e| function_call(cast, vec![e]))
            .collect(),
        named: false,
    })
}

/// `name = value` view argument, built as the `=` expression it prints as so
/// the re-parse in `print_for_clickhouse` yields the same AST.
fn named_arg(name: &str, value: Expr) -> FunctionArg {
    FunctionArg::Unnamed(FunctionArgExpr::Expr(Expr::BinaryOp {
        left: Box::new(Expr::Identifier(Ident::new(name))),
        op: BinaryOperator::Eq,
        right: Box::new(value),
    }))
}

fn string_expr(value: &str) -> Expr {
    Expr::Value(ValueWithSpan {
        value: Value::SingleQuotedString(value.to_string()),
        span: sqlparser::tokenizer::Span::empty(),
    })
}

fn strip_settings(statement: &mut Statement) {
    struct SettingsStripper;
    impl VisitorMut for SettingsStripper {
        type Break = ();
        fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
            query.settings = None;
            ControlFlow::Continue(())
        }
    }
    let _ = VisitMut::visit(statement, &mut SettingsStripper);
}

const PRINT_PARSE_MISMATCH: &str = "Query contains syntax that cannot be safely executed";

/// Print the validated statement as the SQL ClickHouse executes, and prove
/// ClickHouse reads back the statement that was validated.
///
/// `sqlparser`'s `Display` does not escape string contents for ClickHouse: it
/// prints `X'…'`/`N'…'` contents verbatim and leaves backslashes in strings
/// and quoted identifiers unescaped. A literal ending in `\` or containing a
/// quote then closes early in ClickHouse, and the text the validator saw as
/// string content (e.g. `FROM spans`, never rewritten) runs as SQL across
/// tenants (LAM-2619). So: re-escape every string literal ClickHouse-style,
/// reject the literal and identifier forms we cannot print safely, then
/// re-parse the output and require the exact AST that passed validation.
/// Returns the SQL and the statement re-parsed from it.
pub(crate) fn print_for_clickhouse(statement: &Statement) -> Result<(String, Statement), String> {
    let mut printable = statement.clone();
    let mut escaper = LiteralEscaper { error: None };
    let _ = VisitMut::visit(&mut printable, &mut escaper);
    if let Some(e) = escaper.error {
        return Err(e);
    }
    let query = statement_sql(&mut printable);

    let dialect = ClickHouseOptionalIntervalDialect::default();
    let tokens = Tokenizer::new(&dialect, &query)
        .tokenize()
        .map_err(|_| PRINT_PARSE_MISMATCH.to_string())?;
    for token in &tokens {
        check_printed_token(token)?;
    }

    let mut reparsed =
        parse_clickhouse_sql(&query).map_err(|_| PRINT_PARSE_MISMATCH.to_string())?;
    if reparsed.len() != 1 || reparsed[0] != *statement {
        return Err(PRINT_PARSE_MISMATCH.to_string());
    }
    Ok((query, reparsed.remove(0)))
}

/// Turn `$$…$$` / `$tag$…$tag$` heredocs into ordinary strings so they print
/// through the escaping path. ClickHouse applies no escapes inside a heredoc,
/// so the value is the string's content as-is.
pub(crate) fn normalize_heredocs(statement: &mut Statement) {
    struct HeredocNormalizer;
    impl VisitorMut for HeredocNormalizer {
        type Break = ();
        fn pre_visit_value(&mut self, value: &mut ValueWithSpan) -> ControlFlow<()> {
            if let Value::DollarQuotedString(heredoc) = &mut value.value {
                value.value = Value::SingleQuotedString(std::mem::take(&mut heredoc.value));
            }
            ControlFlow::Continue(())
        }
    }
    let _ = VisitMut::visit(statement, &mut HeredocNormalizer);
}

/// Rewrites every string literal so the stock printer emits it in
/// ClickHouse's escaped form, and rejects literal kinds it can't print safely.
struct LiteralEscaper {
    error: Option<String>,
}

impl VisitorMut for LiteralEscaper {
    type Break = ();

    fn pre_visit_value(&mut self, value: &mut ValueWithSpan) -> ControlFlow<()> {
        match &mut value.value {
            Value::Number(..) | Value::Boolean(_) | Value::Null | Value::Placeholder(_) => {}
            Value::SingleQuotedString(s) => *s = escape_clickhouse_string(s),
            Value::HexStringLiteral(s) if s.chars().all(|c| c.is_ascii_hexdigit()) => {}
            Value::HexStringLiteral(_) => {
                self.error = Some("Hex string literals may contain only hex digits".to_string());
                return ControlFlow::Break(());
            }
            _ => {
                self.error =
                    Some("Unsupported string literal syntax; use '...' instead".to_string());
                return ControlFlow::Break(());
            }
        }
        ControlFlow::Continue(())
    }
}

/// Escape `s` for a ClickHouse `'…'` literal. Every quote ends up behind a
/// backslash, which the stock printer leaves alone instead of doubling.
fn escape_clickhouse_string(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => escaped.push_str(r"\\"),
            '\'' => escaped.push_str(r"\'"),
            '\0' => escaped.push_str(r"\0"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// Reject tokens in the printed SQL that ClickHouse lexes differently from
/// `sqlparser`, which the re-parse comparison therefore cannot catch.
fn check_printed_token(token: &Token) -> Result<(), String> {
    match token {
        // ClickHouse honours backslash escapes inside quoted identifiers;
        // `sqlparser` does not.
        Token::Word(word) => match word.quote_style {
            None => Ok(()),
            Some('"' | '`') if !word.value.contains(['\\', '\0']) => Ok(()),
            Some(_) => Err("Quoted identifiers may not contain backslashes".to_string()),
        },
        Token::HexStringLiteral(s) if !s.chars().all(|c| c.is_ascii_hexdigit()) => {
            Err(PRINT_PARSE_MISMATCH.to_string())
        }
        // The printer never emits comments or these literal forms; seeing one
        // means a literal's contents escaped its quotes.
        Token::Whitespace(
            Whitespace::SingleLineComment { .. } | Whitespace::MultiLineComment(_),
        )
        | Token::DoubleQuotedString(_)
        | Token::TripleSingleQuotedString(_)
        | Token::TripleDoubleQuotedString(_)
        | Token::DollarQuotedString(_)
        | Token::SingleQuotedByteStringLiteral(_)
        | Token::DoubleQuotedByteStringLiteral(_)
        | Token::TripleSingleQuotedByteStringLiteral(_)
        | Token::TripleDoubleQuotedByteStringLiteral(_)
        | Token::SingleQuotedRawStringLiteral(_)
        | Token::DoubleQuotedRawStringLiteral(_)
        | Token::TripleSingleQuotedRawStringLiteral(_)
        | Token::TripleDoubleQuotedRawStringLiteral(_)
        | Token::NationalStringLiteral(_)
        | Token::QuoteDelimitedStringLiteral(_)
        | Token::NationalQuoteDelimitedStringLiteral(_)
        | Token::EscapedStringLiteral(_)
        | Token::UnicodeStringLiteral(_) => Err(PRINT_PARSE_MISMATCH.to_string()),
        _ => Ok(()),
    }
}

/// The query with every string and number literal replaced by `?`, for
/// logging SQL whose literals may hold customer data. `None` when the query
/// doesn't parse, so the caller can drop it rather than log it raw.
pub fn strip_literals(sql_query: &str) -> Option<String> {
    struct LiteralStripper;
    impl VisitorMut for LiteralStripper {
        type Break = ();
        fn pre_visit_value(&mut self, value: &mut ValueWithSpan) -> ControlFlow<()> {
            if !matches!(
                value.value,
                Value::Null | Value::Boolean(_) | Value::Placeholder(_)
            ) {
                value.value = Value::Placeholder("?".to_string());
            }
            ControlFlow::Continue(())
        }
    }
    let mut statements = parse_clickhouse_sql(sql_query).ok()?;
    for statement in &mut statements {
        let _ = VisitMut::visit(statement, &mut LiteralStripper);
    }
    Some(
        statements
            .iter_mut()
            .map(statement_sql)
            .collect::<Vec<_>>()
            .join("; "),
    )
}

#[cfg(test)]
mod tests;

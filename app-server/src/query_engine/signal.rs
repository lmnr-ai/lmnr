//! `signal(question, type)` in SQL: the saved answer to a free-form question about a trace.
//!
//! One `SELECT` of a query asks, in its `SELECT` list ([`find_analysis`]): its `WHERE` and
//! `LIMIT` pick the traces, and the query around it filters, sorts or groups the answers.
//! The validator rewrites every call into a lookup of `trace_answers_dict`, keyed by the
//! answer key of this project's question ([`AnswerSecret::key`]) and the trace's id. An
//! unanswered question, or one whose run failed, reads as `NULL`. Answers are written by SQL
//! analyses (Signals feature).

use std::{collections::HashSet, ops::ControlFlow, sync::LazyLock};

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlparser::ast::{
    DuplicateTreatment, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArguments,
    GroupByExpr, Ident, LimitClause, ObjectNamePart, OrderByKind, Query, Select, SelectItem,
    SetExpr, TableFactor, TableWithJoins, Value, Visit, Visitor,
};
use uuid::Uuid;

use crate::{data_plane::crypto, signals::fields::MAX_SCORE_OPTIONS};

pub const SIGNAL_FUNCTION: &str = "signal";
/// `__lmnr_answered(question, type)`: whether the question has a saved answer for the trace,
/// `null` included. Not documented; SQL analyses use it to find what is left to run.
pub const ANSWERED_FUNCTION: &str = "__lmnr_answered";
pub const ANSWERS_DICT: &str = "trace_answers_dict";
pub const ANSWERS_DICT_ATTRIBUTE: &str = "value";
const TRACES_TABLE: &str = "traces";
const MAX_QUESTION_LEN: usize = 2_000;
const MAX_ENUM_OPTIONS: usize = 16;

/// Scores count from 0, as the Signals API's do.
const MAX_SCORE: u8 = MAX_SCORE_OPTIONS as u8 - 1;

const USAGE: &str = "signal() takes a question and a type: signal('Is the user frustrated?', \
                     'bool'), where the type is 'bool', 'string', 'number', an array of \
                     options like ['refund', 'complaint', 'other'], or a score range like [0, 5]";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AnswerType {
    Bool,
    String,
    Number,
    Enum {
        options: Vec<String>,
    },
    /// An integer from 0 to `max`, written `[0, max]`.
    Score {
        max: u8,
    },
}

impl AnswerType {
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn name(&self) -> &'static str {
        match self {
            AnswerType::Bool => "bool",
            AnswerType::String => "string",
            AnswerType::Number => "number",
            AnswerType::Enum { .. } => "enum",
            AnswerType::Score { .. } => "score",
        }
    }

    fn clickhouse_type(&self) -> &'static str {
        match self {
            AnswerType::Bool => "Nullable(Bool)",
            AnswerType::String | AnswerType::Enum { .. } => "Nullable(String)",
            AnswerType::Number => "Nullable(Float64)",
            AnswerType::Score { .. } => "Nullable(UInt8)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub text: String,
    pub answer_type: AnswerType,
    /// Hex SHA-256 of the question text and its type: the key answers are saved under.
    pub hash: String,
}

impl Question {
    pub fn new(text: &str, answer_type: AnswerType) -> Self {
        let text = text.trim().to_string();
        let key = serde_json::json!({ "question": text, "answer": answer_type });
        let hash = hex::encode(Sha256::digest(key.to_string().as_bytes()));
        Self {
            text,
            answer_type,
            hash,
        }
    }
}

/// Separates answer keys from every other use of `AEAD_SECRET_KEY`.
const ANSWER_KEY_LABEL: &[u8] = b"lmnr trace_answers answer_key v1";

/// The secret behind answer keys, derived from `AEAD_SECRET_KEY`.
///
/// Answers are saved and looked up under [`AnswerSecret::key`], never under the project id. A
/// query controls every part of its dictionary key at run time (ClickHouse lets a `WITH`
/// alias replace `toUUID` or `tuple`, and a lambda parameter replace `traces.id`), so a key
/// built from the project id can be forged to read another project's answers. This key
/// can't be computed without the secret. Rotating `AEAD_SECRET_KEY` orphans saved answers:
/// they are analyzed, and billed, again.
pub struct AnswerSecret([u8; 32]);

static ANSWER_SECRET: LazyLock<Option<AnswerSecret>> =
    LazyLock::new(|| match crypto::key_from_env() {
        Ok(key) => Some(AnswerSecret::derive(&key)),
        Err(e) => {
            log::error!("{e}: signal() in SQL is off until it is fixed");
            None
        }
    });

impl AnswerSecret {
    /// `None`, logged once, when `AEAD_SECRET_KEY` is unset or malformed.
    pub fn get() -> Option<&'static Self> {
        ANSWER_SECRET.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn for_tests() -> &'static Self {
        static TEST: LazyLock<AnswerSecret> = LazyLock::new(|| AnswerSecret::derive(&[7; 32]));
        &TEST
    }

    fn derive(aead_key: &[u8]) -> Self {
        Self(hmac_sha256(aead_key, &[ANSWER_KEY_LABEL]))
    }

    /// Hex `HMAC-SHA256(secret, project_id ‖ question hash)`: what one project's answers to one
    /// question are saved under. Both parts have a fixed length (16 bytes, 64 hex digits), so
    /// no other pair gives the same input.
    pub fn key(&self, project_id: Uuid, question: &Question) -> String {
        hex::encode(hmac_sha256(
            &self.0,
            &[project_id.as_bytes(), question.hash.as_bytes()],
        ))
    }
}

fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// `signal()`: the answer, typed.
    Answer,
    /// `__lmnr_answered()`: whether there is one.
    Answered,
}

/// Which lookup `f` calls, if any, however it is cased.
pub fn lookup_of(f: &Function) -> Option<Lookup> {
    let [ObjectNamePart::Identifier(name)] = f.name.0.as_slice() else {
        return None;
    };
    if name.quote_style.is_some() {
        return None;
    }
    if name.value.eq_ignore_ascii_case(SIGNAL_FUNCTION) {
        Some(Lookup::Answer)
    } else if name.value.eq_ignore_ascii_case(ANSWERED_FUNCTION) {
        Some(Lookup::Answered)
    } else {
        None
    }
}

/// The question a `signal(...)` call asks. Both arguments must be literals.
pub fn parse_call(f: &Function) -> Result<Question, String> {
    if !matches!(f.parameters, FunctionArguments::None)
        || f.filter.is_some()
        || f.over.is_some()
        || !f.within_group.is_empty()
    {
        return Err(USAGE.to_string());
    }
    let FunctionArguments::List(list) = &f.args else {
        return Err(USAGE.to_string());
    };
    if !list.clauses.is_empty()
        || matches!(list.duplicate_treatment, Some(DuplicateTreatment::Distinct))
    {
        return Err(USAGE.to_string());
    }
    let args: Vec<&Expr> = list
        .args
        .iter()
        .map(|arg| match arg {
            FunctionArg::Unnamed(FunctionArgExpr::Expr(expr)) => Ok(expr),
            _ => Err(USAGE.to_string()),
        })
        .collect::<Result<_, _>>()?;
    let [question, answer_type] = args.as_slice() else {
        return Err(USAGE.to_string());
    };
    let text = string_literal(question).ok_or_else(|| USAGE.to_string())?;
    if text.trim().is_empty() || text.chars().count() > MAX_QUESTION_LEN {
        return Err(format!(
            "signal() questions must be 1 to {MAX_QUESTION_LEN} characters"
        ));
    }
    Ok(Question::new(text, parse_answer_type(answer_type)?))
}

fn parse_answer_type(expr: &Expr) -> Result<AnswerType, String> {
    if let Some(name) = string_literal(expr) {
        return match name.trim().to_ascii_lowercase().as_str() {
            "bool" | "boolean" => Ok(AnswerType::Bool),
            "string" => Ok(AnswerType::String),
            "number" => Ok(AnswerType::Number),
            _ => Err(USAGE.to_string()),
        };
    }
    let Expr::Array(array) = expr else {
        return Err(USAGE.to_string());
    };
    if array.elem.iter().any(|elem| number_literal(elem).is_some()) {
        return parse_score(&array.elem);
    }
    let options = array
        .elem
        .iter()
        .map(|elem| string_literal(elem).map(|s| s.trim().to_string()))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| USAGE.to_string())?;
    let mut distinct = options.clone();
    distinct.sort();
    distinct.dedup();
    if options.len() < 2
        || options.len() > MAX_ENUM_OPTIONS
        || distinct.len() != options.len()
        || options.iter().any(String::is_empty)
    {
        return Err(format!(
            "signal() options must be 2 to {MAX_ENUM_OPTIONS} distinct, non-empty strings"
        ));
    }
    Ok(AnswerType::Enum { options })
}

fn parse_score(range: &[Expr]) -> Result<AnswerType, String> {
    let bounds: Option<Vec<u8>> = range
        .iter()
        .map(|elem| number_literal(elem)?.parse().ok())
        .collect();
    match bounds.as_deref() {
        Some(&[0, max]) if (1..=MAX_SCORE).contains(&max) => Ok(AnswerType::Score { max }),
        _ => Err(format!(
            "signal() scores are a range from 0: [0, max], with max from 1 to {MAX_SCORE}"
        )),
    }
}

fn number_literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Value(value) => match &value.value {
            Value::Number(n, _) => Some(n),
            _ => None,
        },
        Expr::Nested(inner) => number_literal(inner),
        _ => None,
    }
}

fn string_literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Value(value) => match &value.value {
            Value::SingleQuotedString(s) => Some(s),
            Value::DollarQuotedString(s) => Some(&s.value),
            _ => None,
        },
        Expr::Nested(inner) => string_literal(inner),
        _ => None,
    }
}

/// `JSONExtract(dictGetOrNull('trace_answers_dict', 'value', ('<answer key>', <trace_id>)),
/// '<type>')`: the expression a `signal()` call becomes, or `isNotNull(dictGetOrNull(...))`
/// for `__lmnr_answered()`. A failed run is saved as NULL, so it reads as unanswered; an
/// answer of `null` is saved as `'null'`, so it doesn't.
pub(crate) fn answer_lookup(
    lookup: Lookup,
    question: &Question,
    answer_key: &str,
    trace_id: Expr,
) -> Expr {
    let key = Expr::Tuple(vec![string(answer_key), trace_id]);
    let answer = call(
        "dictGetOrNull",
        vec![string(ANSWERS_DICT), string(ANSWERS_DICT_ATTRIBUTE), key],
    );
    match lookup {
        Lookup::Answer => call(
            "JSONExtract",
            vec![answer, string(question.answer_type.clickhouse_type())],
        ),
        Lookup::Answered => call("isNotNull", vec![answer]),
    }
}

/// Whether `f` is a lookup [`answer_lookup`] built with one of `answer_keys`: the only
/// dictionary read a validated query may contain.
pub(crate) fn is_answer_lookup(f: &Function, answer_keys: &HashSet<String>) -> bool {
    let FunctionArguments::List(list) = &f.args else {
        return false;
    };
    let args: Vec<&Expr> = list
        .args
        .iter()
        .filter_map(|arg| match arg {
            FunctionArg::Unnamed(FunctionArgExpr::Expr(expr)) => Some(expr),
            _ => None,
        })
        .collect();
    let [dict, attribute, Expr::Tuple(key)] = args.as_slice() else {
        return false;
    };
    let [Expr::Value(answer_key), trace_id] = key.as_slice() else {
        return false;
    };
    args.len() == list.args.len()
        && string_literal(dict) == Some(ANSWERS_DICT)
        && string_literal(attribute) == Some(ANSWERS_DICT_ATTRIBUTE)
        && matches!(&answer_key.value, Value::SingleQuotedString(k) if answer_keys.contains(k))
        && matches!(trace_id, Expr::Identifier(_) | Expr::CompoundIdentifier(_))
}

fn string(value: &str) -> Expr {
    Expr::value(Value::SingleQuotedString(value.to_string()))
}

fn call(name: &str, args: Vec<Expr>) -> Expr {
    super::validator::function_call(name, args)
}

const SELECT_LIST: &str = "signal() goes in the SELECT list of one query FROM traces: the whole \
     query, a CTE of it, or a subquery in its FROM, and that query's other clauses can't use \
     the answers. To filter, sort or group by an answer, wrap the query: SELECT * FROM \
     (SELECT id, signal('Is the user frustrated?', 'bool') AS frustrated FROM traces) \
     WHERE frustrated";
const ONE_QUERY: &str = "only one SELECT can call signal(): ask every question in the same one";
const FROM_TRACES: &str =
    "the query that calls signal() must read FROM traces, with no joins; join in an outer query";
const ONE_ROW: &str = "the query that calls signal() must return one row per trace, with no \
     GROUP BY, aggregates, DISTINCT or HAVING. Group in an outer query: SELECT c, count() FROM \
     (SELECT signal('Category?', ['a', 'b']) AS c FROM traces) GROUP BY c";
const ORDER_BY_POSITION: &str = "the query that calls signal() can't ORDER BY a column position \
     or ALL with a LIMIT; order by column names";
const IN_LAMBDA: &str = "signal() can't be called inside a lambda";

/// The functions a lookup calls ([`answer_lookup`]); `tuple` builds its key from `(a, b)`.
/// A `WITH` lambda by one of these names would replace it, and so choose the trace an
/// answer is read for.
const LOOKUP_FUNCTIONS: &[&str] = &["tuple", "dictGetOrNull", "JSONExtract", "isNotNull"];

/// The prefix of every column the SQL-analysis planner adds. A `traces` alias with it would
/// collide with one, and the planner's queries would fail the shadowing check.
pub const RESERVED_PREFIX: &str = "__lmnr_";

/// ClickHouse resolves `t.id` through an alias named `t` before the table, so another name
/// for the qualifier would let a query pick the trace an answer is read for.
fn shadowed(qualifier: &Ident) -> String {
    format!(
        "signal() reads the trace id as {0}.id, so nothing else in the query may be named {0}: \
         rename the alias, CTE or lambda parameter",
        qualifier.value
    )
}

/// Where the query that calls `signal()` sits in the statement. Its `WHERE` may use the
/// statement's CTEs, so the planner keeps the ones it sees.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// The whole statement.
    Whole,
    /// The statement's CTE at this index, which sees the CTEs before it.
    Cte(usize),
    /// A subquery in the statement's `FROM`, which sees all of them.
    From,
}

/// The one query of a statement that calls `signal()`. Its `WHERE` and `LIMIT` pick the
/// traces an analysis runs on.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub struct Analysis<'a> {
    pub query: &'a Query,
    pub site: Site,
    /// The `traces` alias, or `traces`: what the trace id is read with.
    pub qualifier: Ident,
    /// Every call, in order.
    pub calls: Vec<Function>,
    /// Columns of its `SELECT` list that hold an answer, directly or through another.
    answer_aliases: HashSet<String>,
}

impl Analysis<'_> {
    /// Whether `expr` calls `signal()` or names a column that holds an answer.
    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn uses_answer(&self, expr: &Expr) -> bool {
        uses_answer(expr, &self.answer_aliases)
    }
}

/// Finds the query of a statement that calls `signal()` and checks the one rule for it: a
/// single `SELECT` asks, in its `SELECT` list only; it is the statement, one of its CTEs, or a
/// subquery in its `FROM`; it reads `FROM traces` alone and returns one row per trace. `None`
/// when nothing calls `signal()`.
pub fn find_analysis(statement: &Query) -> Result<Option<Analysis<'_>>, String> {
    let total = count_calls(statement);
    if total == 0 {
        return Ok(None);
    }
    let mut asking = sites(statement).into_iter().filter_map(|(site, query)| {
        let SetExpr::Select(select) = query.body.as_ref() else {
            return None;
        };
        let calls = projection_calls(select);
        (!calls.is_empty()).then_some((site, query, select, calls))
    });
    let Some((site, query, select, calls)) = asking.next() else {
        return Err(SELECT_LIST.into());
    };
    if asking.next().is_some() {
        return Err(ONE_QUERY.into());
    }
    if calls.len() != total {
        return Err(SELECT_LIST.into());
    }
    let qualifier = traces_qualifier(query).ok_or(FROM_TRACES)?;
    let reserved = qualifier.value.get(..RESERVED_PREFIX.len());
    if reserved.is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_PREFIX)) {
        return Err(format!(
            "the traces alias of the query that calls signal() can't start with \
             {RESERVED_PREFIX}"
        ));
    }
    if calls_in_lambda(statement) {
        return Err(IN_LAMBDA.into());
    }
    let aliased = matches!(
        select.from.as_slice(),
        [TableWithJoins {
            relation: TableFactor::Table { alias: Some(_), .. },
            ..
        }]
    );
    if names(statement, &qualifier.value) > usize::from(aliased) {
        return Err(shadowed(&qualifier));
    }
    if let Some(function) = LOOKUP_FUNCTIONS.iter().find(|f| names(statement, f) > 0) {
        return Err(format!(
            "signal() can't be used in a query that names something {function}: rename it"
        ));
    }
    if aggregates(select) {
        return Err(ONE_ROW.into());
    }
    check_generated_names(select)?;
    let answer_aliases = answer_aliases(select);
    let order = match query.order_by.as_ref().map(|order| &order.kind) {
        Some(OrderByKind::Expressions(exprs)) => exprs.iter().map(|o| &o.expr).collect(),
        Some(OrderByKind::All(_)) if query.limit_clause.is_some() => {
            return Err(ORDER_BY_POSITION.into());
        }
        _ => Vec::new(),
    };
    let limit_by = match &query.limit_clause {
        Some(LimitClause::LimitOffset { limit_by, .. }) => limit_by.iter().collect(),
        _ => Vec::new(),
    };
    let mut clauses = (select.selection.iter())
        .chain(&select.prewhere)
        .chain(&select.qualify)
        .chain(order.iter().copied())
        .chain(limit_by);
    if clauses.any(|expr| uses_answer(expr, &answer_aliases)) {
        return Err(SELECT_LIST.into());
    }
    let positional =
        |expr: &&Expr| matches!(expr, Expr::Value(v) if matches!(v.value, Value::Number(..)));
    if query.limit_clause.is_some() && order.iter().any(positional) {
        return Err(ORDER_BY_POSITION.into());
    }
    Ok(Some(Analysis {
        query,
        site,
        qualifier,
        calls,
        answer_aliases,
    }))
}

/// The queries of a statement that may call `signal()`.
fn sites(statement: &Query) -> Vec<(Site, &Query)> {
    let mut sites = vec![(Site::Whole, statement)];
    for (i, cte) in statement
        .with
        .iter()
        .flat_map(|w| &w.cte_tables)
        .enumerate()
    {
        sites.push((Site::Cte(i), cte.query.as_ref()));
    }
    if let SetExpr::Select(select) = statement.body.as_ref() {
        let relations = select
            .from
            .iter()
            .flat_map(|t| std::iter::once(&t.relation).chain(t.joins.iter().map(|j| &j.relation)));
        for relation in relations {
            if let TableFactor::Derived { subquery, .. } = relation {
                sites.push((Site::From, subquery.as_ref()));
            }
        }
    }
    sites
}

/// The qualifier of `query`'s trace id: its alias for `traces`, or the table name, when
/// `traces` is the query's whole `FROM`.
pub(crate) fn traces_qualifier(query: &Query) -> Option<Ident> {
    let SetExpr::Select(select) = query.body.as_ref() else {
        return None;
    };
    let [TableWithJoins { relation, joins }] = select.from.as_slice() else {
        return None;
    };
    let TableFactor::Table {
        name,
        alias,
        args: None,
        ..
    } = relation
    else {
        return None;
    };
    let is_traces = matches!(name.0.last(), Some(ObjectNamePart::Identifier(table))
        if table.value.eq_ignore_ascii_case(TRACES_TABLE));
    if !joins.is_empty() || !is_traces {
        return None;
    }
    Some(
        alias
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_else(|| Ident::new(TRACES_TABLE)),
    )
}

/// Whether a lambda's body calls `signal()`: its trace id would be whatever the lambda reads.
fn calls_in_lambda(statement: &Query) -> bool {
    struct InLambda;
    impl Visitor for InLambda {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            match expr {
                Expr::Lambda(lambda) if count_calls(&lambda.body) > 0 => ControlFlow::Break(()),
                _ => ControlFlow::Continue(()),
            }
        }
    }
    statement.visit(&mut InLambda).is_break()
}

/// How many times `statement` gives `name` to something: a CTE or `WITH` alias, a `SELECT`
/// alias, a lambda parameter, a named expression or a table alias (an `ARRAY JOIN` alias is
/// one). Subquery aliases are left out: they never shadow a column. Compared without case,
/// which rejects more than ClickHouse resolves.
fn names(statement: &Query, name: &str) -> usize {
    struct Names<'a> {
        name: &'a str,
        count: usize,
    }
    impl Names<'_> {
        fn see(&mut self, ident: &Ident) {
            if ident.value.eq_ignore_ascii_case(self.name) {
                self.count += 1;
            }
        }
        fn see_set(&mut self, body: &SetExpr) {
            match body {
                SetExpr::Select(select) => {
                    for item in &select.projection {
                        if let SelectItem::ExprWithAlias { alias, .. } = item {
                            self.see(alias);
                        }
                    }
                }
                SetExpr::SetOperation { left, right, .. } => {
                    self.see_set(left);
                    self.see_set(right);
                }
                // A nested query is visited on its own.
                _ => {}
            }
        }
    }
    impl Visitor for Names<'_> {
        type Break = ();
        fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
            for cte in query.with.iter().flat_map(|w| &w.cte_tables) {
                self.see(&cte.alias.name);
            }
            self.see_set(&query.body);
            ControlFlow::Continue(())
        }
        fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<()> {
            if let TableFactor::Table {
                alias: Some(alias), ..
            } = table
            {
                self.see(&alias.name);
            }
            ControlFlow::Continue(())
        }
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            match expr {
                Expr::Lambda(lambda) => {
                    for param in lambda.params.iter() {
                        self.see(&param.name);
                    }
                }
                Expr::Named { name, .. } => self.see(name),
                _ => {}
            }
            ControlFlow::Continue(())
        }
    }
    let mut names = Names { name, count: 0 };
    let _ = statement.visit(&mut names);
    names.count
}

/// How many `signal()` calls `node` makes.
pub fn count_calls(node: &impl Visit) -> usize {
    struct Count(usize);
    impl Visitor for Count {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            if let Expr::Function(f) = expr
                && lookup_of(f).is_some()
            {
                self.0 += 1;
            }
            ControlFlow::Continue(())
        }
    }
    let mut count = Count(0);
    let _ = node.visit(&mut count);
    count.0
}

/// The calls in `select`'s own `SELECT` list. A subquery's calls belong to the subquery, so
/// they are left out, and [`find_analysis`] then rejects them as misplaced.
fn projection_calls(select: &Select) -> Vec<Function> {
    struct Calls {
        calls: Vec<Function>,
        /// Subqueries entered.
        depth: usize,
    }
    impl Visitor for Calls {
        type Break = ();
        fn pre_visit_query(&mut self, _query: &Query) -> ControlFlow<()> {
            self.depth += 1;
            ControlFlow::Continue(())
        }
        fn post_visit_query(&mut self, _query: &Query) -> ControlFlow<()> {
            self.depth -= 1;
            ControlFlow::Continue(())
        }
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            if self.depth == 0
                && let Expr::Function(f) = expr
                && lookup_of(f).is_some()
            {
                self.calls.push(f.clone());
            }
            ControlFlow::Continue(())
        }
    }
    let mut calls = Calls {
        calls: Vec::new(),
        depth: 0,
    };
    let _ = select.projection.visit(&mut calls);
    calls.calls
}

/// The name the validator gives a `SELECT` list item that calls `signal()` and has no alias:
/// its SQL text, so the column isn't named after the rewritten lookup and its answer key.
/// Nothing in it needs escaping in a quoted identifier: `print_for_clickhouse` rejects a
/// backslash in one (ClickHouse reads it as an escape), and sqlparser leaves a doubled
/// backtick undoubled, which fails the re-parse check.
pub(crate) fn column_name(expr: &Expr) -> String {
    expr.to_string()
        .chars()
        .map(|c| match c {
            '`' => '\'',
            '\\' => '/',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// The names [`column_name`] gives the `SELECT` list's unaliased items that call `signal()`.
fn generated_names(select: &Select) -> Vec<(String, &Expr)> {
    select
        .projection
        .iter()
        .filter_map(|item| match item {
            SelectItem::UnnamedExpr(expr) if count_calls(expr) > 0 => {
                Some((column_name(expr), expr))
            }
            _ => None,
        })
        .collect()
}

/// A generated name must name one column: ClickHouse rejects two expressions under one alias,
/// and rows keyed by column name would keep only one of them.
fn check_generated_names(select: &Select) -> Result<(), String> {
    let generated = generated_names(select);
    for (i, (name, expr)) in generated.iter().enumerate() {
        let aliased = select.projection.iter().any(
            |item| matches!(item, SelectItem::ExprWithAlias { alias, .. } if alias.value == *name),
        );
        let repeated = generated[..i]
            .iter()
            .any(|(other, other_expr)| other == name && other_expr != expr);
        if aliased || repeated {
            return Err(format!(
                "the column {name} is named after its SQL, and another column has that name: \
                 give it an alias"
            ));
        }
    }
    Ok(())
}

/// The `SELECT` list's aliases that hold an answer: their expression calls `signal()` or
/// names such an alias, however indirectly.
fn answer_aliases(select: &Select) -> HashSet<String> {
    let aliased: Vec<(&Ident, &Expr)> = select
        .projection
        .iter()
        .filter_map(|item| match item {
            SelectItem::ExprWithAlias { expr, alias } => Some((alias, expr)),
            _ => None,
        })
        .collect();
    // A generated name holds an answer too: `WHERE`, `ORDER BY` and the rest may not use it.
    let mut answers: HashSet<String> = generated_names(select)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    loop {
        let found: Vec<String> = aliased
            .iter()
            .filter(|(alias, expr)| !answers.contains(&alias.value) && uses_answer(expr, &answers))
            .map(|(alias, _)| alias.value.clone())
            .collect();
        if found.is_empty() {
            return answers;
        }
        answers.extend(found);
    }
}

fn uses_answer(expr: &Expr, answer_aliases: &HashSet<String>) -> bool {
    struct Uses<'a>(&'a HashSet<String>);
    impl Visitor for Uses<'_> {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            let uses = match expr {
                Expr::Function(f) => lookup_of(f).is_some(),
                Expr::Identifier(ident) => self.0.contains(&ident.value),
                _ => false,
            };
            match uses {
                true => ControlFlow::Break(()),
                false => ControlFlow::Continue(()),
            }
        }
    }
    expr.visit(&mut Uses(answer_aliases)).is_break()
}

/// Whether `select` aggregates: it returns a row per group, not per trace.
fn aggregates(select: &Select) -> bool {
    select.distinct.is_some()
        || select.having.is_some()
        || !matches!(&select.group_by, GroupByExpr::Expressions(exprs, _) if exprs.is_empty())
        || select.projection.iter().any(|item| match item {
            SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } => {
                contains_aggregate(expr)
            }
            _ => false,
        })
}

/// ClickHouse aggregate functions, before combinators. Covers the common families; a query
/// that aggregates with one not listed passes [`find_analysis`], and ClickHouse then rejects
/// its lookup's trace id, which is neither grouped nor aggregated.
const AGGREGATES: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "any",
    "anylast",
    "anyheavy",
    "argmin",
    "argmax",
    "uniq",
    "uniqexact",
    "uniqcombined",
    "uniqcombined64",
    "uniqhll12",
    "uniqtheta",
    "median",
    "quantile",
    "quantiles",
    "quantileexact",
    "quantiletiming",
    "quantiletdigest",
    "quantilesexact",
    "quantilestiming",
    "quantilestdigest",
    "grouparray",
    "groupuniqarray",
    "grouparraydistinct",
    "groupbitand",
    "groupbitor",
    "groupbitxor",
    "groupconcat",
    "topk",
    "topkweighted",
    "stddevpop",
    "stddevsamp",
    "varpop",
    "varsamp",
    "covarpop",
    "covarsamp",
    "corr",
    "summap",
    "minmap",
    "maxmap",
    "avgweighted",
    "entropy",
    "histogram",
    "simplelinearregression",
    "first_value",
    "last_value",
    "sumwithoverflow",
    "sumkahan",
    "singlevalueornull",
    "boundingratio",
    "retention",
    "windowfunnel",
    "sequencematch",
    "sequencecount",
    "stddev",
    "variance",
];

const COMBINATORS: &[&str] = &[
    "if",
    "array",
    "distinct",
    "ornull",
    "ordefault",
    "state",
    "merge",
    "mergestate",
    "foreach",
    "resample",
    "map",
    "simplestate",
];

fn is_aggregate(name: &str) -> bool {
    let mut name = name.to_ascii_lowercase();
    loop {
        if AGGREGATES.contains(&name.as_str()) {
            return true;
        }
        let Some(stripped) = COMBINATORS
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix).filter(|rest| !rest.is_empty()))
        else {
            return false;
        };
        name = stripped.to_string();
    }
}

fn contains_aggregate(expr: &Expr) -> bool {
    struct Aggregate;
    impl Visitor for Aggregate {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
            if let Expr::Function(f) = expr
                && f.over.is_none()
                && let [ObjectNamePart::Identifier(name)] = f.name.0.as_slice()
                && is_aggregate(&name.value)
            {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        }
    }
    expr.visit(&mut Aggregate).is_break()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_are_recognized_through_combinators() {
        for name in [
            "count",
            "countIf",
            "uniqExactIf",
            "quantilesTDigest",
            "sumArray",
        ] {
            assert!(is_aggregate(name), "{name}");
        }
        for name in ["toDate", "if", "lower", "arrayMap"] {
            assert!(!is_aggregate(name), "{name}");
        }
    }
}

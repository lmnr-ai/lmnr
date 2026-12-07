//! SQL `ask('question')`: the AI-search confidence (0..1) that the row's trace
//! contains a step matching the question (`ai_search::search`).
//!
//! ClickHouse cannot embed a question, so `ask` never reaches it. The engine
//! first collects the questions (`collect_questions`), resolves each one to
//! trace scores outside the query, and the validator then replaces every call
//! with a lookup over those scores, before any of its own checks run:
//!
//! `ask('q')` → `transform(toString(<trace id>), ['<id>', …], [<score>, …], 0.)`
//!
//! The trace id is the optional second argument, else `id` when the call's
//! own SELECT reads `traces` and `trace_id` for every other table. Only literals
//! and the caller's own expression are inserted, so the result is validated
//! exactly like hand-written SQL, and rows still come from the
//! policy-scoped views: the scores cannot widen what the caller sees.
//! `ask("q")` is accepted too, the way the question tends to be written.

use std::{collections::HashMap, ops::ControlFlow};

use sqlparser::ast::{
    Expr, FunctionArg, FunctionArgExpr, FunctionArguments, Ident, Query, SelectItem, SetExpr,
    Statement, TableFactor, Value, Visit, VisitMut, Visitor, VisitorMut,
};
use uuid::Uuid;

use super::validator::parse_clickhouse_sql;

const ASK_FUNCTION: &str = "ask";
const KEY_PLACEHOLDER: &str = "__lmnr_ask_key";

/// Per question, the traces it matched and their confidence.
pub type AskScores = HashMap<String, Vec<(Uuid, f64)>>;

/// Distinct questions of every `ask()` call, in order. Unparseable SQL has
/// none: the validator reports the parse error itself.
pub fn collect_questions(sql: &str) -> Result<Vec<String>, String> {
    if !sql.to_lowercase().contains(ASK_FUNCTION) {
        return Ok(Vec::new());
    }
    let Ok(statements) = parse_clickhouse_sql(sql) else {
        return Ok(Vec::new());
    };
    let mut collector = Collector {
        questions: Vec::new(),
        error: None,
    };
    for statement in &statements {
        let _ = statement.visit(&mut collector);
    }
    match collector.error {
        Some(e) => Err(e),
        None => Ok(collector.questions),
    }
}

/// Replace every `ask()` call in `statement`; a question missing from
/// `scores` is an error (AI search is not configured).
pub(crate) fn rewrite_ask_calls(
    statement: &mut Statement,
    scores: &AskScores,
) -> Result<(), String> {
    let mut rewriter = Rewriter {
        scores,
        default_keys: Vec::new(),
        error: None,
    };
    let _ = VisitMut::visit(statement, &mut rewriter);
    match rewriter.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

struct AskCall<'a> {
    question: String,
    key: Option<&'a Expr>,
}

/// `Ok(None)` for any other expression.
fn parse_ask_call(expr: &Expr) -> Result<Option<AskCall<'_>>, String> {
    let Expr::Function(f) = expr else {
        return Ok(None);
    };
    let is_ask = f.name.0.len() == 1
        && f.name
            .0
            .last()
            .and_then(|p| p.as_ident())
            .is_some_and(|i| i.value.eq_ignore_ascii_case(ASK_FUNCTION));
    if !is_ask {
        return Ok(None);
    }
    let usage =
        "ask() takes a question string and optionally a trace id: ask('question'[, trace_id])";
    let FunctionArguments::List(list) = &f.args else {
        return Err(usage.to_string());
    };
    let args: Vec<&Expr> = list
        .args
        .iter()
        .map(|arg| match arg {
            FunctionArg::Unnamed(FunctionArgExpr::Expr(e)) => Ok(e),
            _ => Err(usage.to_string()),
        })
        .collect::<Result<_, _>>()?;
    let question = match args.first() {
        Some(Expr::Value(v)) => match &v.value {
            Value::SingleQuotedString(s) => s.clone(),
            _ => return Err(usage.to_string()),
        },
        Some(Expr::Identifier(Ident {
            value,
            quote_style: Some('"'),
            ..
        })) => value.clone(),
        _ => return Err(usage.to_string()),
    };
    if question.trim().is_empty() || args.len() > 2 || list.duplicate_treatment.is_some() {
        return Err(usage.to_string());
    }
    Ok(Some(AskCall {
        question: question.trim().to_string(),
        key: args.get(1).copied(),
    }))
}

struct Collector {
    questions: Vec<String>,
    error: Option<String>,
}

impl Visitor for Collector {
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<()> {
        match parse_ask_call(expr) {
            Ok(Some(call)) => {
                if !self.questions.contains(&call.question) {
                    self.questions.push(call.question);
                }
                ControlFlow::Continue(())
            }
            Ok(None) => ControlFlow::Continue(()),
            Err(e) => {
                self.error = Some(e);
                ControlFlow::Break(())
            }
        }
    }
}

struct Rewriter<'a> {
    scores: &'a AskScores,
    /// The default trace-id column of each enclosing query, innermost last.
    default_keys: Vec<Expr>,
    error: Option<String>,
}

/// `id` for a query over `traces` (qualified by its alias, if any), else `trace_id`.
fn default_key(query: &Query) -> Expr {
    let column = |name: &str, alias: Option<&Ident>| match alias {
        Some(alias) => Expr::CompoundIdentifier(vec![alias.clone(), Ident::new(name)]),
        None => Expr::Identifier(Ident::new(name)),
    };
    if let SetExpr::Select(select) = query.body.as_ref()
        && let Some(from) = select.from.first()
        && let TableFactor::Table { name, alias, .. } = &from.relation
    {
        let alias = alias.as_ref().map(|a| &a.name);
        let table = name
            .0
            .last()
            .and_then(|p| p.as_ident())
            .map(|i| i.value.to_lowercase());
        if table.as_deref() == Some("traces") {
            return column("id", alias);
        }
        return column("trace_id", alias);
    }
    column("trace_id", None)
}

fn replacement(scores: &[(Uuid, f64)]) -> Result<Expr, String> {
    let sql = if scores.is_empty() {
        "SELECT toFloat64(0)".to_string()
    } else {
        let ids = scores
            .iter()
            .map(|(id, _)| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(", ");
        let values = scores
            .iter()
            .map(|(_, c)| format!("{c:.4}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("SELECT transform(toString({KEY_PLACEHOLDER}), [{ids}], [{values}], 0.)")
    };
    let mut statements = parse_clickhouse_sql(&sql).map_err(|e| e.to_string())?;
    if let Some(Statement::Query(query)) = statements.pop()
        && let SetExpr::Select(mut select) = *query.body
        && let Some(SelectItem::UnnamedExpr(expr)) = select.projection.pop()
    {
        return Ok(expr);
    }
    Err("failed to build ask() replacement".to_string())
}

struct KeySubstituter<'a>(&'a Expr);

impl VisitorMut for KeySubstituter<'_> {
    type Break = ();

    fn post_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<()> {
        if matches!(expr, Expr::Identifier(i) if i.value == KEY_PLACEHOLDER) {
            *expr = self.0.clone();
        }
        ControlFlow::Continue(())
    }
}

impl VisitorMut for Rewriter<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        self.default_keys.push(default_key(query));
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &mut Query) -> ControlFlow<()> {
        self.default_keys.pop();
        ControlFlow::Continue(())
    }

    // Post-order, so a replaced call's own arguments were already visited.
    fn post_visit_expr(&mut self, expr: &mut Expr) -> ControlFlow<()> {
        let call = match parse_ask_call(expr) {
            Ok(Some(call)) => call,
            Ok(None) => return ControlFlow::Continue(()),
            Err(e) => {
                self.error = Some(e);
                return ControlFlow::Break(());
            }
        };
        let Some(scores) = self.scores.get(&call.question) else {
            self.error = Some(
                "ask() needs AI search, which is not configured on this deployment".to_string(),
            );
            return ControlFlow::Break(());
        };
        let key = match call.key {
            Some(key) => key.clone(),
            None => self
                .default_keys
                .last()
                .cloned()
                .unwrap_or(Expr::Identifier(Ident::new("trace_id"))),
        };
        match replacement(scores) {
            Ok(mut new_expr) => {
                let _ = VisitMut::visit(&mut new_expr, &mut KeySubstituter(&key));
                *expr = new_expr;
                ControlFlow::Continue(())
            }
            Err(e) => {
                self.error = Some(e);
                ControlFlow::Break(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_engine::validator::QueryValidator;

    const PROJECT: &str = "00000000-0000-0000-0000-000000000001";
    const TRACE_A: &str = "aaaaaaaa-0000-0000-0000-000000000001";
    const TRACE_B: &str = "aaaaaaaa-0000-0000-0000-000000000002";

    fn scores(question: &str) -> AskScores {
        HashMap::from([(
            question.to_string(),
            vec![
                (TRACE_A.parse().unwrap(), 0.91234),
                (TRACE_B.parse().unwrap(), 0.5),
            ],
        )])
    }

    fn validate(sql: &str, scores: &AskScores) -> Result<String, String> {
        QueryValidator::default()
            .validate_and_secure_query_with_asks(sql, PROJECT, "{}", scores)
            .map(|v| v.query)
    }

    #[test]
    fn collects_distinct_questions_in_either_quote_style() {
        let sql = r#"SELECT ask("The agent leaked PII") AS c, ask('looped', trace_id)
            FROM spans WHERE ask('The agent leaked PII') > 0.5"#;
        assert_eq!(
            collect_questions(sql).unwrap(),
            vec!["The agent leaked PII".to_string(), "looped".to_string()]
        );
        assert!(
            collect_questions("SELECT id FROM traces")
                .unwrap()
                .is_empty()
        );
        assert!(collect_questions("SELECT ask(1) FROM traces").is_err());
        assert!(collect_questions("SELECT ask('a', id, 3) FROM traces").is_err());
    }

    #[test]
    fn rewrites_to_a_lookup_keyed_on_the_trace_id() {
        let sql = r#"SELECT ask("The agent leaked PII") AS confidence, id FROM traces
            WHERE confidence > 0.5 ORDER BY confidence DESC"#;
        let out = validate(sql, &scores("The agent leaked PII")).unwrap();
        assert!(
            out.contains(&format!(
                "transform(toString(id), ['{TRACE_A}', '{TRACE_B}'], [0.9123, 0.5000], 0.)"
            )),
            "{out}"
        );
        assert!(out.contains("traces_v1("), "{out}");
        assert!(!out.to_lowercase().contains("ask("), "{out}");
    }

    #[test]
    fn defaults_to_trace_id_outside_traces_and_honors_an_explicit_key() {
        let out = validate("SELECT ask('q') FROM spans s", &scores("q")).unwrap();
        assert!(out.contains("transform(toString(s.trace_id)"), "{out}");

        let out = validate(
            "SELECT t.session_id, max(ask('q', t.id)) FROM traces t GROUP BY t.session_id",
            &scores("q"),
        )
        .unwrap();
        assert!(out.contains("transform(toString(t.id)"), "{out}");
    }

    #[test]
    fn no_matches_is_a_constant_zero() {
        let out = validate(
            "SELECT ask('q') FROM traces",
            &HashMap::from([("q".to_string(), vec![])]),
        )
        .unwrap();
        assert!(out.contains("toFloat64(0)"), "{out}");
    }

    #[test]
    fn unresolved_questions_are_rejected() {
        let err = validate("SELECT ask('q') FROM traces", &AskScores::new()).unwrap_err();
        assert!(err.contains("not configured"), "{err}");
    }

    #[test]
    fn the_key_argument_is_still_validated() {
        let err = validate(
            "SELECT ask('q', (SELECT any(trace_id) FROM default.spans_raw)) FROM traces",
            &scores("q"),
        )
        .unwrap_err();
        assert!(!err.is_empty());
    }
}

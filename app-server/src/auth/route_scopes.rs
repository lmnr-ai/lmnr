//! Every `/v1` and `/v1/cli` route with the scope its handler declares. A new route fails this
//! test until its handler takes `Auth<require::…>` or `CallerAuth<require::…>` and the route is
//! added to [`ROUTES`], so a scope change is always visible in review.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use regex::Regex;

use super::scope::Scope;

/// Handlers, relative to `api::v1`, under the scope each declares. Every entry names the handler
/// (actix turns it into a unit struct), so a renamed or deleted one fails to compile. Put
/// `#[cfg(...)]` on an entry whose handler exists only behind a feature.
macro_rules! route_scopes {
    ($($scope:ident => [$($(#[$attr:meta])* $handler:path),* $(,)?]),+ $(,)?) => {
        const ROUTES: &[(&str, Scope)] =
            &[$($($(#[$attr])* (stringify!($handler), Scope::$scope),)*)+];

        const _: () = {
            use crate::api::v1::*;
            $($($(#[$attr])* let _ = $handler;)*)+
        };
    };
}

route_scopes! {
    TracesIngest => [
        browser_sessions::create_session_event,
        labeling_queues::create_labeling_queues_items,
        logs::process_logs,
        metrics::process_metrics,
        spans::create_spans,
        traces::process_traces,
        traces_metadata::update_trace_metadata,
    ],
    TracesRead => [
        rollouts::lookup_cache,
        sql::execute_sql_query,
        cli::sql::get_sql_schema,
        cli::sql::execute_sql_query,
    ],
    TracesAnnotate => [
        tag::tag_trace,
        cli::tag::tag_trace,
    ],
    EvalsRead => [
        hosted_evals::missing_layers,
        hosted_evals::get_sandbox,
        hosted_evals::get_command,
        hosted_evals::download_file,
        hosted_evals::download_upload,
        hosted_evals::get_run_logs,
        rollouts::list_blocks,
        cli::hosted_evals::missing_layers,
        cli::hosted_evals::get_run_logs,
        cli::hosted_evals::get_sandbox,
        cli::rollouts::list_blocks,
    ],
    EvalsWrite => [
        evals::init_eval,
        evals::update_eval,
        evals::save_eval_trials,
        evals::update_eval_trial,
        hosted_evals::upload_layer,
        hosted_evals::create_image,
        hosted_evals::ensure_snapshot,
        hosted_evals::create_sandbox,
        hosted_evals::delete_sandbox,
        hosted_evals::start_command,
        hosted_evals::upload_file,
        hosted_evals::create_upload,
        hosted_evals::upload_index,
        hosted_evals::upload_job,
        hosted_evals::upload_job_index,
        hosted_evals::start_run,
        hosted_evals::append_run_logs,
        hosted_evals::end_run_logs,
        rollouts::register_session,
        rollouts::add_block,
        rollouts::delete,
        cli::hosted_evals::upload_layer,
        cli::hosted_evals::create_image,
        cli::hosted_evals::create_upload,
        cli::hosted_evals::upload_index,
        cli::hosted_evals::start_run,
        cli::rollouts::register_session,
        cli::rollouts::add_block,
        cli::rollouts::update_name,
    ],
    DatasetsRead => [
        datasets::get_dataset,
        datasets::get_datasets,
        datasets::get_datapoints,
        datasets::get_parquet,
        datasets_v2::missing_versions,
        datasets_v2::download_version,
        cli::datasets::get_dataset,
        cli::datasets::get_datasets,
        cli::datasets::get_datapoints,
        cli::datasets_v2::missing_versions,
        cli::datasets_v2::download_version,
    ],
    DatasetsWrite => [
        datasets::create_dataset,
        datasets::update_dataset,
        datasets::delete_dataset,
        datasets::create_datapoints,
        datasets_v2::upload_version,
        datasets_v2::upload_version_index,
        cli::datasets::create_dataset,
        cli::datasets::update_dataset,
        cli::datasets::delete_dataset,
        cli::datasets::create_datapoints,
        cli::datasets_v2::upload_version,
        cli::datasets_v2::upload_version_index,
    ],
    SignalsRead => [
        signals::list_signals,
        signals::get_signal,
        signals::list_signal_versions,
        cli::signals::list_signals,
        cli::signals::get_signal,
        cli::signals::list_signal_versions,
    ],
    SignalsWrite => [
        signals::create_signal,
        signals::update_signal,
        signals::delete_signal,
        cli::signals::create_signal,
        cli::signals::update_signal,
        cli::signals::delete_signal,
    ],
    DashboardsWrite => [
        cli::dashboards::create_dashboard,
        cli::dashboards::rename_dashboard,
        cli::dashboards::delete_dashboard,
        cli::dashboards::upsert_charts,
        cli::dashboards::delete_charts,
        cli::table_views::create_view,
        cli::table_views::update_view,
        cli::table_views::delete_view,
    ],
    AlertsWrite => [
        cli::alerts::create_alert,
        cli::alerts::update_alert,
        cli::alerts::delete_alert,
    ],
    LlmProfilesRead => [
        llm_profiles::list_llm_profiles,
        llm_profiles::get_llm_profile,
        cli::llm_profiles::list_llm_profiles,
        cli::llm_profiles::get_llm_profile,
    ],
    LlmProfilesWrite => [
        llm_profiles::create_llm_profile,
        llm_profiles::update_llm_profile,
        llm_profiles::delete_llm_profile,
        cli::llm_profiles::create_llm_profile,
        cli::llm_profiles::update_llm_profile,
        cli::llm_profiles::delete_llm_profile,
    ],
    ProjectsRead => [
        projects::get_current_project,
        cli::list_projects,
        cli::resolve_project,
    ],
}

/// Routes outside the scope system, with the reason.
const EXEMPT: &[(&str, &str)] = &[
    (
        "mcp::mcp_handler",
        "one route for every MCP tool; each tool call is checked against its own scope",
    ),
    (
        "rystic::download",
        "trial-token auth, not a Laminar credential",
    ),
    (
        "rystic::license_check",
        "trial-token auth, not a Laminar credential",
    ),
];

struct Route {
    handler: String,
    scope: Option<Scope>,
}

fn handler_files(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            handler_files(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

/// The handler module path relative to `api::v1`: `cli/datasets.rs` → `cli::datasets`.
fn module_of(root: &Path, file: &Path) -> String {
    let relative = file.strip_prefix(root).unwrap().with_extension("");
    let parts: Vec<String> = relative
        .iter()
        .map(|part| part.to_string_lossy().to_string())
        .filter(|part| part != "mod")
        .collect();
    parts.join("::")
}

/// The text between a function's opening parenthesis and its matching close.
fn parameters(source: &str, open: usize) -> &str {
    let mut depth = 0;
    for (offset, c) in source[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return &source[open + 1..open + offset];
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced parameters");
}

fn routes() -> Vec<Route> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/api/v1");
    let mut files = Vec::new();
    handler_files(&root, &mut files);

    let attribute =
        Regex::new(r#"#\[(?:actix_web::)?(?:get|post|put|patch|delete)\("[^"]*"\)\]"#).unwrap();
    let function = Regex::new(r"fn\s+(\w+)\s*(?:<[^>]*>)?\s*\(").unwrap();
    let extractor = Regex::new(r"\b(?:Auth|CallerAuth)\s*<\s*require::(\w+)\s*>").unwrap();

    let mut routes = Vec::new();
    for file in files {
        let source = fs::read_to_string(&file).unwrap();
        let module = module_of(&root, &file);
        for attr in attribute.captures_iter(&source) {
            let end = attr.get(0).unwrap().end();
            let function = function.captures(&source[end..]).unwrap();
            let open = end + function.get(0).unwrap().end() - 1;
            let scope = extractor
                .captures(parameters(&source, open))
                .map(|scope| scope_of(&scope[1]));
            routes.push(Route {
                handler: format!("{module}::{}", &function[1]),
                scope,
            });
        }
    }
    routes
}

/// Marker names are the `Scope` variant names.
fn scope_of(marker: &str) -> Scope {
    *Scope::ALL
        .iter()
        .find(|scope| format!("{scope:?}") == marker)
        .unwrap_or_else(|| panic!("unknown scope marker {marker}"))
}

/// One line per fix that turns `listed` into `declared`.
fn fixes(declared: &BTreeMap<&str, Scope>, listed: &BTreeMap<&str, Scope>) -> Vec<String> {
    let mut fixes = Vec::new();
    for (handler, scope) in declared {
        match listed.get(handler) {
            None => fixes.push(format!("add {handler} under {scope:?}")),
            Some(listed) if listed != scope => {
                fixes.push(format!("move {handler} from {listed:?} to {scope:?}"))
            }
            Some(_) => {}
        }
    }
    for handler in listed
        .keys()
        .filter(|handler| !declared.contains_key(*handler))
    {
        fixes.push(format!("remove {handler}: not a scoped route"));
    }
    fixes
}

#[test]
fn every_route_declares_its_scope() {
    let routes = routes();
    let exempt: BTreeSet<&str> = EXEMPT.iter().map(|(handler, _)| *handler).collect();

    let missing: Vec<&str> = routes
        .iter()
        .filter(|route| route.scope.is_none() && !exempt.contains(route.handler.as_str()))
        .map(|route| route.handler.as_str())
        .collect();
    assert!(
        missing.is_empty(),
        "handlers without an `Auth<require::…>` or `CallerAuth<require::…>` argument: {missing:?}"
    );
    for handler in &exempt {
        assert!(
            routes
                .iter()
                .any(|route| route.handler == *handler && route.scope.is_none()),
            "exempt handler {handler} is gone or now declares a scope"
        );
    }

    let mut listed = BTreeMap::new();
    for (handler, scope) in ROUTES {
        assert!(
            listed.insert(*handler, *scope).is_none(),
            "{handler} is listed twice in `ROUTES`"
        );
    }
    let declared: BTreeMap<&str, Scope> = routes
        .iter()
        .filter_map(|route| Some((route.handler.as_str(), route.scope?)))
        .collect();
    let fixes = fixes(&declared, &listed);
    assert!(
        fixes.is_empty(),
        "`ROUTES` disagrees with the handlers:\n{}",
        fixes.join("\n")
    );
}

/// The scope check reproduces the surface rule only if ingestion routes, and only they, need
/// `traces:ingest`: an ingest-only key holds nothing else.
#[test]
fn ingest_scope_matches_the_ingest_surface() {
    let main =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/main.rs")).unwrap();
    let service = Regex::new(r"api::v1::((?:\w+::)*\w+)").unwrap();
    let mounted: BTreeSet<String> = main
        .split("web::scope(")
        .filter(|scope| scope.contains("project_ingestion_auth()"))
        .flat_map(|scope| service.captures_iter(scope).map(|c| c[1].to_string()))
        .collect();
    assert!(!mounted.is_empty(), "no ingestion scope found in main.rs");

    let declared: BTreeSet<String> = routes()
        .into_iter()
        .filter(|route| route.scope == Some(Scope::TracesIngest))
        .map(|route| route.handler)
        .collect();
    assert_eq!(declared, mounted);
}

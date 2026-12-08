//! Every `/v1` and `/v1/cli` route with the scope its handler declares. A new route fails this
//! test until its handler takes `Auth<require::…>` or `CallerAuth<require::…>` and the route is
//! added to [`ROUTES`], so a scope change is always visible in review.

use std::{collections::BTreeSet, fs, path::Path};

use regex::Regex;

use super::scope::Scope;

/// `METHOD handler scope`, handlers relative to `api::v1`, in file order.
const ROUTES: &str = "
POST browser_sessions::create_session_event traces:ingest
POST cli::alerts::create_alert alerts:write
PATCH cli::alerts::update_alert alerts:write
DELETE cli::alerts::delete_alert alerts:write
POST cli::dashboards::create_dashboard dashboards:write
PATCH cli::dashboards::rename_dashboard dashboards:write
DELETE cli::dashboards::delete_dashboard dashboards:write
PUT cli::dashboards::upsert_charts dashboards:write
DELETE cli::dashboards::delete_charts dashboards:write
POST cli::datasets::create_dataset datasets:write
GET cli::datasets::get_dataset datasets:read
PATCH cli::datasets::update_dataset datasets:write
DELETE cli::datasets::delete_dataset datasets:write
GET cli::datasets::get_datasets datasets:read
GET cli::datasets::get_datapoints datasets:read
POST cli::datasets::create_datapoints datasets:write
POST cli::datasets_v2::missing_versions datasets:read
PUT cli::datasets_v2::upload_version datasets:write
PUT cli::datasets_v2::upload_version_index datasets:write
GET cli::datasets_v2::download_version datasets:read
POST cli::hosted_evals::missing_layers evals:read
PUT cli::hosted_evals::upload_layer evals:write
POST cli::hosted_evals::create_image evals:write
POST cli::hosted_evals::create_upload evals:write
PUT cli::hosted_evals::upload_index evals:write
POST cli::hosted_evals::start_run evals:write
GET cli::hosted_evals::get_run_logs evals:read
GET cli::hosted_evals::get_sandbox evals:read
GET cli::llm_profiles::list_llm_profiles llm_profiles:read
GET cli::llm_profiles::get_llm_profile llm_profiles:read
POST cli::llm_profiles::create_llm_profile llm_profiles:write
PATCH cli::llm_profiles::update_llm_profile llm_profiles:write
DELETE cli::llm_profiles::delete_llm_profile llm_profiles:write
GET cli::list_projects projects:read
POST cli::resolve_project projects:read
POST cli::rollouts::register_session evals:write
GET cli::rollouts::list_blocks evals:read
POST cli::rollouts::add_block evals:write
PATCH cli::rollouts::update_name evals:write
POST cli::signals::create_signal signals:write
GET cli::signals::list_signals signals:read
GET cli::signals::get_signal signals:read
GET cli::signals::list_signal_versions signals:read
PATCH cli::signals::update_signal signals:write
DELETE cli::signals::delete_signal signals:write
GET cli::sql::get_sql_schema traces:read
POST cli::sql::execute_sql_query traces:read
POST cli::table_views::create_view dashboards:write
PATCH cli::table_views::update_view dashboards:write
DELETE cli::table_views::delete_view dashboards:write
POST cli::tag::tag_trace traces:annotate
POST datasets::create_dataset datasets:write
GET datasets::get_dataset datasets:read
PATCH datasets::update_dataset datasets:write
DELETE datasets::delete_dataset datasets:write
GET datasets::get_datasets datasets:read
GET datasets::get_datapoints datasets:read
POST datasets::create_datapoints datasets:write
GET datasets::get_parquet datasets:read
POST datasets_v2::missing_versions datasets:read
PUT datasets_v2::upload_version datasets:write
PUT datasets_v2::upload_version_index datasets:write
GET datasets_v2::download_version datasets:read
POST evals::init_eval evals:write
POST evals::update_eval evals:write
POST evals::save_eval_trials evals:write
POST evals::update_eval_trial evals:write
POST hosted_evals::missing_layers evals:read
PUT hosted_evals::upload_layer evals:write
POST hosted_evals::create_image evals:write
POST hosted_evals::ensure_snapshot evals:write
POST hosted_evals::create_sandbox evals:write
GET hosted_evals::get_sandbox evals:read
DELETE hosted_evals::delete_sandbox evals:write
POST hosted_evals::start_command evals:write
GET hosted_evals::get_command evals:read
PUT hosted_evals::upload_file evals:write
GET hosted_evals::download_file evals:read
POST hosted_evals::create_upload evals:write
GET hosted_evals::download_upload evals:read
PUT hosted_evals::upload_index evals:write
PUT hosted_evals::upload_job evals:write
PUT hosted_evals::upload_job_index evals:write
POST hosted_evals::start_run evals:write
POST hosted_evals::append_run_logs evals:write
POST hosted_evals::end_run_logs evals:write
GET hosted_evals::get_run_logs evals:read
POST labeling_queues::create_labeling_queues_items traces:ingest
GET llm_profiles::list_llm_profiles llm_profiles:read
GET llm_profiles::get_llm_profile llm_profiles:read
POST llm_profiles::create_llm_profile llm_profiles:write
PATCH llm_profiles::update_llm_profile llm_profiles:write
DELETE llm_profiles::delete_llm_profile llm_profiles:write
POST logs::process_logs traces:ingest
POST metrics::process_metrics traces:ingest
GET projects::get_current_project projects:read
POST rollouts::register_session evals:write
POST rollouts::lookup_cache traces:read
GET rollouts::list_blocks evals:read
POST rollouts::add_block evals:write
DELETE rollouts::delete evals:write
POST signals::create_signal signals:write
GET signals::list_signals signals:read
GET signals::get_signal signals:read
GET signals::list_signal_versions signals:read
PATCH signals::update_signal signals:write
DELETE signals::delete_signal signals:write
POST spans::create_spans traces:ingest
POST sql::execute_sql_query traces:read
POST tag::tag_trace traces:annotate
POST traces::process_traces traces:ingest
POST traces_metadata::update_trace_metadata traces:ingest
";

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
    method: String,
    handler: String,
    scope: Option<String>,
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
        Regex::new(r#"#\[(?:actix_web::)?(get|post|put|patch|delete)\("[^"]*"\)\]"#).unwrap();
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
                .map(|scope| scope[1].to_string());
            routes.push(Route {
                method: attr[1].to_uppercase(),
                handler: format!("{module}::{}", &function[1]),
                scope,
            });
        }
    }
    routes
}

/// Marker names are the `Scope` variant names; the listing shows the wire names.
fn scope_name(marker: &str) -> &'static str {
    Scope::ALL
        .iter()
        .find(|scope| format!("{scope:?}") == marker)
        .unwrap_or_else(|| panic!("unknown scope marker {marker}"))
        .as_str()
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

    let listing: Vec<String> = routes
        .iter()
        .filter_map(|route| {
            let scope = scope_name(route.scope.as_deref()?);
            Some(format!("{} {} {scope}", route.method, route.handler))
        })
        .collect();
    let expected: Vec<&str> = ROUTES
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    assert!(
        listing == expected,
        "route scopes changed; update `ROUTES` to:\n{}",
        listing.join("\n")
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

    let ingest = format!("{:?}", Scope::TracesIngest);
    let declared: BTreeSet<String> = routes()
        .into_iter()
        .filter(|route| route.scope.as_deref() == Some(ingest.as_str()))
        .map(|route| route.handler)
        .collect();
    assert_eq!(declared, mounted);
}

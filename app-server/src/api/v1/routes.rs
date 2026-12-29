use actix_web::{
    HttpRequest,
    middleware::from_fn,
    web::{self, JsonConfig, ServiceConfig},
};

use super::{
    alerts, dashboards, datasets, datasets_v2, evals, hosted_evals, llm_profiles, projects,
    rollouts, signals, sql, table_views, tag, trajectories,
};
#[cfg(feature = "signals")]
use crate::signals::private::{api::routes::run_signals, sql_analysis};
use crate::{env, posthog};

const CLI_ALIAS_PREFIX: &str = "/v1/cli/";

/// Whether the request came in on `/v1/cli`, for the rare handler whose answer there must
/// stay as pinned CLI versions know it.
pub fn is_cli_alias(req: &HttpRequest) -> bool {
    req.path().starts_with(CLI_ALIAS_PREFIX)
}

/// Every route a project key or a user token reaches. A route is added here once, and
/// classified in `audit::middleware::classify`.
///
/// Actix matches in registration order, so a literal path goes before a dynamic segment that
/// would also match it.
pub fn configure(cfg: &mut ServiceConfig) {
    let sql_scope = web::scope("/sql")
        .wrap(from_fn(posthog::usage::sql_query_usage))
        .service(sql::execute_sql_query)
        .service(sql::get_sql_schema);
    #[cfg(feature = "signals")]
    let sql_scope = sql_scope
        .service(sql_analysis::routes::api_list_analyses)
        .service(sql_analysis::routes::api_get_analysis)
        .service(sql_analysis::routes::api_cancel_analysis);

    let trajectory_payload_limit = env::trace_imports::TRAJECTORY_PAYLOAD_LIMIT.get();

    cfg.service(projects::get_current_project)
        .service(projects::list_projects)
        .service(projects::resolve_project)
        .service(sql_scope)
        .service(web::scope("/tag").service(tag::tag_trace))
        .service(
            web::scope("/trajectories")
                .app_data(JsonConfig::default().limit(trajectory_payload_limit))
                .service(trajectories::upload),
        )
        .service(llm_profiles::list_llm_profiles)
        .service(llm_profiles::create_llm_profile)
        .service(llm_profiles::get_llm_profile)
        .service(llm_profiles::update_llm_profile)
        .service(llm_profiles::delete_llm_profile)
        .service(datasets::create_dataset)
        .service(datasets::get_datasets)
        .service(datasets::get_datapoints)
        .service(datasets::create_datapoints)
        .service(datasets::get_parquet)
        .service(datasets::get_dataset)
        .service(datasets::update_dataset)
        .service(datasets::delete_dataset)
        .service(evals::init_eval)
        .service(evals::update_eval)
        .service(evals::save_eval_trials)
        .service(evals::update_eval_trial)
        .service(datasets_v2::missing_versions)
        .service(datasets_v2::upload_version)
        .service(datasets_v2::upload_version_index)
        .service(datasets_v2::download_version)
        .service(hosted_evals::missing_layers)
        .service(hosted_evals::upload_layer)
        .service(hosted_evals::ensure_snapshot)
        .service(hosted_evals::create_image)
        .service(hosted_evals::create_sandbox)
        .service(hosted_evals::get_sandbox)
        .service(hosted_evals::delete_sandbox)
        .service(hosted_evals::start_command)
        .service(hosted_evals::get_command)
        .service(hosted_evals::upload_file)
        .service(hosted_evals::download_file)
        .service(hosted_evals::create_upload)
        .service(hosted_evals::download_upload)
        .service(hosted_evals::upload_index)
        .service(hosted_evals::upload_job)
        .service(hosted_evals::upload_job_index)
        .service(hosted_evals::start_run)
        .service(hosted_evals::append_run_logs)
        .service(hosted_evals::end_run_logs)
        .service(hosted_evals::get_run_logs)
        .service(signals::create_signal)
        .service(signals::list_signals)
        .service(signals::list_signal_versions)
        .service(signals::get_signal)
        .service(signals::update_signal)
        .service(signals::delete_signal)
        .service(alerts::create_alert)
        .service(alerts::update_alert)
        .service(alerts::delete_alert)
        .service(dashboards::create_dashboard)
        .service(dashboards::rename_dashboard)
        .service(dashboards::delete_dashboard)
        .service(dashboards::upsert_charts)
        .service(dashboards::delete_charts)
        .service(table_views::create_view)
        .service(table_views::update_view)
        .service(table_views::delete_view)
        .service(rollouts::register_session)
        .service(rollouts::update_name)
        .service(rollouts::lookup_cache)
        .service(rollouts::list_blocks)
        .service(rollouts::add_block)
        .service(rollouts::delete);

    #[cfg(feature = "signals")]
    cfg.service(run_signals);
}

#[cfg(test)]
mod tests {
    use actix_web::{App, http::Method, http::StatusCode, test};

    use super::*;

    /// One route per area.
    const ROUTES: [(Method, &str); 16] = [
        (Method::GET, "/project"),
        (Method::GET, "/projects"),
        (Method::GET, "/datasets"),
        (Method::POST, "/evals"),
        (Method::POST, "/sql/query"),
        (Method::GET, "/sql/schema"),
        (Method::POST, "/signals"),
        (Method::POST, "/alerts"),
        (Method::POST, "/dashboards"),
        (Method::POST, "/views"),
        (Method::GET, "/llm-profiles"),
        (Method::POST, "/trajectories"),
        (Method::POST, "/tag"),
        (Method::POST, "/hosted-evals/runs"),
        (
            Method::PATCH,
            "/rollouts/11111111-1111-4111-8111-111111111111/name",
        ),
        (Method::POST, "/eval-datasets/org/name/versions/missing"),
    ];

    /// No auth middleware or app data here, so a routed request fails in an extractor (401, 500);
    /// only an unknown path is a 404.
    #[actix_web::test]
    async fn both_mounts_serve_the_same_tree() {
        let app = test::init_service(
            App::new()
                .service(web::scope("/v1/cli").configure(configure))
                .service(web::scope("/v1").configure(configure)),
        )
        .await;
        for prefix in ["/v1", "/v1/cli"] {
            for (method, path) in ROUTES {
                let uri = format!("{prefix}{path}");
                let request = test::TestRequest::default()
                    .method(method.clone())
                    .uri(&uri)
                    .insert_header(("content-type", "application/json"))
                    .set_payload("{}")
                    .to_request();
                let response = test::call_service(&app, request).await;
                assert_ne!(response.status(), StatusCode::NOT_FOUND, "{method} {uri}");
            }
        }
    }
}

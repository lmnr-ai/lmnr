use actix_web::{HttpResponse, post, web};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    db::{DB, metric_alerts::get_muted_errors},
    metric_alerts::{
        cadence::check_interval_minutes,
        preview::{MAX_PREVIEW_HOURS, preview},
        rule::Rule,
    },
};

use super::ResponseResult;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRequest {
    /// The rule as stored in `alerts.metadata`. It does not have to be saved.
    pub rule: Value,
    /// Set for a saved rule, so the replay uses its check grid.
    pub alert_id: Option<Uuid>,
    pub hours: Option<i64>,
    /// Replays with these error groups muted instead of the project's own,
    /// to show what muting them would change. Fingerprints in decimal.
    pub muted_errors: Option<Vec<String>>,
}

/// Replays a metric rule over recent history and reports the incidents it
/// would have opened.
#[post("metric-alerts/preview")]
pub async fn preview_metric_alert(
    req: web::Json<PreviewRequest>,
    path: web::Path<Uuid>,
    clickhouse: web::Data<clickhouse::Client>,
    db: web::Data<DB>,
) -> ResponseResult {
    let project_id = path.into_inner();
    let PreviewRequest {
        rule,
        alert_id,
        hours,
        muted_errors,
    } = req.into_inner();

    let rule = match Rule::parse(&rule) {
        Ok(rule) => rule,
        Err(error) => return Ok(HttpResponse::BadRequest().json(json!({ "error": error }))),
    };
    let muted = match muted_errors {
        Some(muted) => muted.iter().filter_map(|f| f.parse().ok()).collect(),
        None => get_muted_errors(&db.pool, &project_id).await?,
    };
    let result = preview(
        clickhouse.get_ref(),
        &project_id,
        &rule,
        &alert_id.unwrap_or_default(),
        hours.unwrap_or(MAX_PREVIEW_HOURS),
        &muted,
    )
    .await?;

    Ok(HttpResponse::Ok().json(result))
}

#[derive(Deserialize)]
pub struct ValidateRequest {
    pub rule: Value,
}

/// Checks a rule before it is saved and says how often it would be checked.
/// Every writer of `alerts.metadata` goes through this, so the UI and the CLI
/// accept exactly the rules the scheduler can run.
#[post("metric-alerts/validate")]
pub async fn validate_metric_alert(req: web::Json<ValidateRequest>) -> ResponseResult {
    let rule = match Rule::parse(&req.rule) {
        Ok(rule) => rule,
        Err(error) => return Ok(HttpResponse::BadRequest().json(json!({ "error": error }))),
    };
    let interval = check_interval_minutes(&rule);

    Ok(HttpResponse::Ok().json(json!({
        "checkIntervalMinutes": interval,
        "firesAfterMinutes": interval * rule.checks_in_a_row as i64,
    })))
}

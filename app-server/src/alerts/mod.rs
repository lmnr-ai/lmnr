//! Alert writes for the `/v1` API and the Laminar agent. Everything about them (validation,
//! recipients, Slack channel lookup) lives in the frontend's `lib/actions/alerts`; this module
//! forwards through `next_api` as `user_id`, whose email `notifyMe` subscribes. A project API key
//! passes `None`: it has no user, and its creator is never notified in its place. Reads go through
//! SQL (`alerts`, `alert_targets`, `alert_filters`).
//!
//! Bodies and results are the frontend's shapes (`CreateAlertBodySchema` / `UpdateAlertBodySchema`
//! in, `CliAlert` out), forwarded unparsed so the frontend stays their one definition.

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::next_api::{self, NextApiError};

fn alert_path(alert_id: Uuid) -> String {
    format!("alerts/{alert_id}")
}

pub async fn create_alert(
    http_client: &reqwest::Client,
    project_id: Uuid,
    user_id: Option<Uuid>,
    body: Value,
) -> Result<Value, NextApiError> {
    next_api::call_as(
        http_client,
        Method::POST,
        project_id,
        user_id,
        "alerts",
        Some(body),
    )
    .await
}

/// Omitted fields are kept; a 404 when the alert is not in the project.
pub async fn update_alert(
    http_client: &reqwest::Client,
    project_id: Uuid,
    user_id: Option<Uuid>,
    alert_id: Uuid,
    body: Value,
) -> Result<Value, NextApiError> {
    let path = alert_path(alert_id);
    next_api::call_as(
        http_client,
        Method::PATCH,
        project_id,
        user_id,
        &path,
        Some(body),
    )
    .await
}

/// Targets and filters go with it.
pub async fn delete_alert(
    http_client: &reqwest::Client,
    project_id: Uuid,
    user_id: Option<Uuid>,
    alert_id: Uuid,
) -> Result<(), NextApiError> {
    let path = alert_path(alert_id);
    let _: Value = next_api::call_as(
        http_client,
        Method::DELETE,
        project_id,
        user_id,
        &path,
        None,
    )
    .await?;
    Ok(())
}

/// The recipients a signal create names for the alerts it makes, as the request sent them.
#[derive(Debug, Default)]
pub struct RecipientsInput {
    pub emails: Option<Vec<String>>,
    pub slack_channels: Option<Vec<String>>,
    pub notify_me: Option<bool>,
}

impl RecipientsInput {
    pub fn is_empty(&self) -> bool {
        self.emails.is_none() && self.slack_channels.is_none() && self.notify_me.is_none()
    }
}

/// Checked recipients, ready to store as `alert_targets`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlertRecipients {
    pub emails: Vec<String>,
    pub slack_channels: Vec<SlackTarget>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackTarget {
    pub integration_id: Uuid,
    pub channel_id: String,
    pub channel_name: String,
}

/// Checks that the emails belong to workspace members and finds the Slack channels, by the same
/// rules as [`create_alert`]. A 4xx names what is wrong.
pub async fn resolve_recipients(
    http_client: &reqwest::Client,
    project_id: Uuid,
    user_id: Option<Uuid>,
    input: RecipientsInput,
) -> Result<AlertRecipients, NextApiError> {
    let body = json!({
        "emails": input.emails,
        "slackChannels": input.slack_channels,
        "notifyMe": input.notify_me,
    });
    next_api::call_as(
        http_client,
        Method::POST,
        project_id,
        user_id,
        "alert-recipients",
        Some(body),
    )
    .await
}

//! Signal CRUD. Ungated — writing a row is a DB write; processing is feature-gated.
//!
//! The API exposes `trigger` (when to evaluate) and `filters` (whether to run) as
//! sibling fields, while storage stays one `signal_triggers` row (`value` /
//! `filters`) — so the evaluator and the drawer are untouched.
//!
//! Inputs carry no `mode`: a `mode` key from an older client is ignored like any
//! other unknown key.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::alerts::{self, AlertRecipients, RecipientsInput};
use crate::cache::keys::{SIGNAL_NAME_CACHE_KEY, SIGNAL_TRIGGERS_CACHE_KEY};
use crate::cache::{Cache, CacheTrait};
use crate::db::signal_triggers::{TriggerPatch, TriggerRow};
use crate::db::signals::{CreateSignalError, SignalRow, SignalUpdate, SignalVersionRow};
use crate::db::{DB, llm_profiles, projects, signal_triggers, signals, users};
use crate::features::{Feature, is_feature_enabled};
use crate::next_api::NextApiError;
use crate::signals::fields::{self, Field};
use crate::utils::limits::get_workspace_info_for_project_id;

/// Stored condition columns; a `Trigger` maps to and from them.
const CONDITION_COLUMN_ROOT_SPAN_FINISHED: &str = "root_span_finished";
const CONDITION_COLUMN_SPAN_NAME: &str = "span_name";

/// `span_name` operators meaning "fires when one of these spans finished".
/// `evaluate_trigger_condition` also implements `ne` (fires when NONE did), which
/// `Trigger::SpanName` cannot express — add a variant before widening this list.
const SPAN_NAME_POSITIVE_OPERATORS: &[&str] = &["eq", "includes"];

enum ValueRule {
    FiniteNumber,
    OneOf(&'static [&'static str]),
    /// A non-empty list of non-blank names. A bare string is rejected, not
    /// coerced: `includes`/`not_includes` are the only operators these columns
    /// accept and both are list-valued, so a scalar is a caller bug.
    NonBlankList,
}

struct FilterColumn {
    name: &'static str,
    operators: &'static [&'static str],
    value: ValueRule,
}

/// Keep in lockstep with `evaluate.rs` and `trigger-filter-field.tsx`. Every
/// column needs one in `ch/private/trace_stats.rs` (the cumulative-state read).
const FILTER_COLUMNS: &[FilterColumn] = &[
    FilterColumn {
        name: "total_token_count",
        operators: &["eq", "ne", "gt", "gte", "lt", "lte"],
        value: ValueRule::FiniteNumber,
    },
    FilterColumn {
        name: "status",
        operators: &["eq", "ne"],
        value: ValueRule::OneOf(&["error", "success"]),
    },
    // Set membership over a list. The pre-`includes` `eq`/`ne` shape is not
    // accepted — migration 0107 converted every row, and the evaluator no
    // longer honours it, so writing one back would create a dead filter.
    FilterColumn {
        name: "span_names",
        operators: &["includes", "not_includes"],
        value: ValueRule::NonBlankList,
    },
    FilterColumn {
        name: "tags",
        operators: &["includes", "not_includes"],
        value: ValueRule::NonBlankList,
    },
];

const SIGNAL_NAME_MAX_LEN: usize = 255;

#[derive(Debug, thiserror::Error)]
pub enum CrudError {
    #[error("{0}")]
    Validation(String),
    #[error("A signal named \"{0}\" already exists in this project")]
    DuplicateName(String),
    #[error("Signal not found")]
    SignalNotFound,
    #[error("Signals aren't included in the Free plan. Upgrade to Pro or Scale to create signals.")]
    FreePlan,
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl From<CreateSignalError> for CrudError {
    fn from(e: CreateSignalError) -> Self {
        match e {
            CreateSignalError::DuplicateName(name) => CrudError::DuplicateName(name),
            CreateSignalError::Other(e) => CrudError::Internal(e),
        }
    }
}

impl From<NextApiError> for CrudError {
    fn from(e: NextApiError) -> Self {
        match e {
            NextApiError::Status { status, message } if status < 500 => {
                CrudError::Validation(message)
            }
            e => CrudError::Internal(e.into()),
        }
    }
}

pub fn error_response(e: CrudError) -> actix_web::HttpResponse {
    use actix_web::HttpResponse;
    match e {
        CrudError::Validation(m) => HttpResponse::BadRequest().json(json!({ "error": m })),
        // Display impl, not the payload — DuplicateName's field is the bare name.
        e @ CrudError::DuplicateName(_) => {
            HttpResponse::Conflict().json(json!({ "error": e.to_string() }))
        }
        e @ CrudError::SignalNotFound => {
            HttpResponse::NotFound().json(json!({ "error": e.to_string() }))
        }
        e @ CrudError::FreePlan => {
            HttpResponse::Forbidden().json(json!({ "error": e.to_string() }))
        }
        CrudError::Internal(err) => {
            log::error!("signal crud error: {err:?}");
            HttpResponse::InternalServerError().json(json!({ "error": "Internal server error" }))
        }
    }
}

/// WHEN a signal is evaluated, answerable from a single span batch. A closed set
/// rather than a `{column, operator, value}` list: these are the only shapes the
/// evaluator implements, so anything else was stored and then never fired.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
#[schemars(
    description = "When a signal is evaluated for a trace.",
    transform = crate::utils::describe_type_tags
)]
pub enum Trigger {
    /// Evaluate the trace once its root span finishes. Right for most traces.
    #[default]
    RootSpanFinished,
    /// A span with any of these names finished. For distributed traces where no
    /// single span is observably the root.
    #[serde(rename_all = "camelCase")]
    SpanName {
        /// Exact span names, as in `spans.name`; the signal runs when any of them finishes.
        span_names: Vec<String>,
    },
}

impl Trigger {
    /// Stored `signal_triggers.value`, in the shapes the drawer writes.
    fn to_conditions(&self) -> Value {
        match self {
            Trigger::RootSpanFinished => json!([{
                "column": CONDITION_COLUMN_ROOT_SPAN_FINISHED,
                "operator": "eq",
                // The evaluator compares the string, not a JSON boolean.
                "value": "true",
            }]),
            Trigger::SpanName { span_names } => json!([{
                "column": CONDITION_COLUMN_SPAN_NAME,
                "operator": "includes",
                "value": span_names,
            }]),
        }
    }

    /// `None` for shapes this enum cannot express without lying about firing —
    /// empty list, a filter column stored as a condition, all-blank names, and
    /// `span_name` + `ne` (see `SPAN_NAME_POSITIVE_OPERATORS`). The GET response
    /// still always carries a trigger (default `rootSpanFinished`); PATCH omit
    /// leaves storage alone, so this None never becomes a write.
    fn from_conditions(conditions: &Value) -> Option<Self> {
        let entries = conditions.as_array()?;
        // `span_name` first: the evaluator ANDs conditions, so a row carrying
        // both only fires on the named span's batch.
        if let Some(entry) = entries.iter().find(|e| {
            e.get("column").and_then(Value::as_str) == Some(CONDITION_COLUMN_SPAN_NAME)
                && e.get("operator")
                    .and_then(Value::as_str)
                    .is_some_and(|op| SPAN_NAME_POSITIVE_OPERATORS.contains(&op))
        }) {
            // Names are NOT trimmed: the evaluator compares them literally.
            let span_names = match entry.get("value") {
                Some(Value::Array(names)) => names
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|n| !n.trim().is_empty())
                    .map(str::to_string)
                    .collect(),
                _ => Vec::new(),
            };
            return (!span_names.is_empty()).then_some(Trigger::SpanName { span_names });
        }

        // An exclusion we did not accept above still gates firing, so this is not
        // a plain root-span trigger either.
        if entries
            .iter()
            .any(|e| e.get("column").and_then(Value::as_str) == Some(CONDITION_COLUMN_SPAN_NAME))
        {
            return None;
        }

        entries
            .iter()
            .any(|e| {
                e.get("column").and_then(Value::as_str) == Some(CONDITION_COLUMN_ROOT_SPAN_FINISHED)
            })
            .then_some(Trigger::RootSpanFinished)
    }

    fn validate(&self) -> Result<(), CrudError> {
        let Trigger::SpanName { span_names } = self else {
            return Ok(());
        };
        if span_names.iter().all(|name| name.trim().is_empty()) {
            return Err(CrudError::Validation(
                "trigger.spanNames requires at least one non-blank span name".to_string(),
            ));
        }
        Ok(())
    }

    /// Drop the blank rows the drawer keeps for typing.
    fn normalized(self) -> Self {
        match self {
            Trigger::SpanName { span_names } => Trigger::SpanName {
                span_names: span_names
                    .into_iter()
                    .map(|name| name.trim().to_string())
                    .filter(|name| !name.is_empty())
                    .collect(),
            },
            other => other,
        }
    }
}

// `JsonSchema`: the MCP signal tools' `outputSchema`.
#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignalResponse {
    pub id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub prompt: String,
    /// The payload each event carries: one key per field, keyed by field name, in order.
    #[serde(serialize_with = "fields::by_name::serialize")]
    #[schemars(with = "fields::by_name::Schema")]
    pub fields: Vec<Field>,
    /// Deprecated: the JSON schema compiled from `fields`, for older clients.
    pub structured_output: Value,
    /// Percent of matching traces evaluated; `null` evaluates every one.
    pub sample_rate: Option<i64>,
    pub disabled: bool,
    #[schemars(with = "String")]
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub trigger: Trigger,
    /// Conditions a trace must meet, as `{"column", "operator", "value"}` objects.
    pub filters: Vec<Value>,
    /// Current definition version (`list_signal_versions`).
    pub version: i32,
    /// Workspace LLM profile id + pinned model; both `null` when the signal
    /// runs on the server's env `LLM_PROVIDER`. The name rides along for display.
    pub llm_profile_id: Option<Uuid>,
    pub llm_profile_name: Option<String>,
    pub model: Option<String>,
}

impl SignalResponse {
    fn new(
        row: SignalRow,
        trigger_row: Option<TriggerRow>,
        llm_profile_name: Option<String>,
    ) -> Self {
        let sample_rate = row.metadata.get("sampleRate").and_then(Value::as_i64);
        let disabled = row
            .metadata
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (trigger, filters) = match trigger_row {
            Some(row) => (
                Trigger::from_conditions(&row.conditions).unwrap_or_default(),
                row.filters.as_array().cloned().unwrap_or_default(),
            ),
            None => (Trigger::default(), Vec::new()),
        };
        let structured_output = fields::to_json_schema(&row.fields);
        Self {
            id: row.id,
            project_id: row.project_id,
            name: row.name,
            prompt: row.prompt,
            fields: row.fields,
            structured_output,
            sample_rate,
            disabled,
            created_at: row.created_at,
            trigger,
            filters,
            version: row.version,
            llm_profile_id: row.llm_profile_id,
            llm_profile_name,
            model: row.llm_model,
        }
    }
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignalVersionResponse {
    pub version: i32,
    /// Stored snapshot of the prompt and payload schema this version ran with.
    pub definition: Value,
    #[schemars(with = "String")]
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<SignalVersionRow> for SignalVersionResponse {
    fn from(row: SignalVersionRow) -> Self {
        let mut definition = row.definition;
        // Older snapshots also hold the schema compiled from their fields.
        if let Some(obj) = definition.as_object_mut() {
            obj.remove("structuredOutputSchema");
        }
        // Snapshots store the list; the API shows fields keyed by name, as everywhere else.
        if let Some(stored) = definition.get_mut("fields")
            && let Ok(list) = serde_json::from_value::<Vec<Field>>(stored.clone())
        {
            *stored = fields::by_name::to_value(&list);
        }
        Self {
            version: row.version,
            definition,
            created_at: row.created_at,
        }
    }
}

/// Profile name for `row`, when it has one. Absent rows (a profile deleted
/// under RESTRICT cannot happen, but a stale cache row could) read as `None`.
async fn llm_profile_name(pool: &PgPool, row: &SignalRow) -> Result<Option<String>, CrudError> {
    let Some(profile_id) = row.llm_profile_id else {
        return Ok(None);
    };
    llm_profiles::get_llm_profile_name(pool, profile_id)
        .await
        .map_err(CrudError::Internal)
}

/// Resolves the CLI's `llmProfileId` + `model` pair to the stored route.
///
/// Self-hosted (`Feature::SignalLlmProfiles`): a complete pair is required when
/// `required`, a half pair is rejected, the id must exist in the project's
/// workspace and the model must be one of the profile's. On Laminar Cloud any
/// profile field is rejected. `Ok(None)` = env routing / leave stored.
async fn resolve_llm_route(
    pool: &PgPool,
    project_id: Uuid,
    llm_profile_id: Option<Uuid>,
    model: Option<String>,
    required: bool,
) -> Result<Option<(Uuid, String)>, CrudError> {
    let model = model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    let profiles_enabled = is_feature_enabled(Feature::SignalLlmProfiles);

    let (profile_id, model) = match (llm_profile_id, model) {
        (None, None) if required && profiles_enabled => {
            return Err(CrudError::Validation(
                "llmProfileId and model are required: pick a workspace LLM profile (`lmnr-cli llm-profile list` or Settings → LLM profiles) and one of its models".to_string(),
            ));
        }
        (None, None) => return Ok(None),
        _ if !profiles_enabled => {
            return Err(CrudError::Validation(
                "Signals run on Laminar's own keys on Laminar Cloud; llmProfileId and model are not accepted".to_string(),
            ));
        }
        (Some(profile_id), Some(model)) => (profile_id, model),
        _ => {
            return Err(CrudError::Validation(
                "llmProfileId and model must be provided together".to_string(),
            ));
        }
    };

    let workspace_id = projects::get_project_workspace_id(pool, project_id)
        .await
        .map_err(CrudError::Internal)?
        .ok_or_else(|| CrudError::Internal(anyhow::anyhow!("project {project_id} not found")))?;
    let (name, models) = llm_profiles::get_llm_profile_route_info(pool, workspace_id, profile_id)
        .await
        .map_err(CrudError::Internal)?
        .ok_or_else(|| {
            CrudError::Validation(format!(
                "LLM profile {profile_id} was not found in this workspace"
            ))
        })?;
    if !models.iter().any(|m| m == &model) {
        return Err(CrudError::Validation(format!(
            "Model \"{model}\" is not part of LLM profile \"{name}\". Available: {}",
            models.join(", ")
        )));
    }
    Ok(Some((profile_id, model)))
}

/// Matches `DEFAULT_SIGNAL_TRIGGER_VALUE` / `DEFAULT_SIGNAL_TRIGGER_FILTERS`.
pub fn default_trigger() -> Trigger {
    Trigger::RootSpanFinished
}

/// Keeps trivial traces from being billed.
pub fn default_filters() -> Vec<Value> {
    vec![json!({ "column": "total_token_count", "operator": "gt", "value": "1000" })]
}

// `JsonSchema`: the MCP `create_signal` tool advertises this shape; doc comments are its field docs.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignalInput {
    /// Display name, unique within the project. Events carry it as `signal_name`.
    #[schemars(length(min = 1, max = 255))]
    pub name: String,
    /// Instruction for the LLM judge: what to look for in a trace and how to fill the payload.
    pub prompt: String,
    /// The payload the judge extracts for each event, keyed by field name, in order, e.g.
    /// `{"reason": {"type": "string", "description": "..."}, "severity": {"type": "enum",
    /// "options": [{"value": "low"}, {"value": "high"}]}}`. 1 to 20 fields, each a string, a
    /// number, a boolean (optional `options`, `[{"value": true, "description": "..."}]`, saying
    /// what an answer means), an enum (2 to 26 options, each with an optional description) or a
    /// score (2 to 6 described options, worth 0, 1, … in order); every one is filled in. Names
    /// are identifiers or dotted paths of them (`metadata.field`).
    #[serde(default, deserialize_with = "fields::by_name::deserialize_option")]
    #[schemars(with = "Option<fields::by_name::Schema>")]
    pub fields: Option<Vec<Field>>,
    /// Deprecated JSON schema form of `fields`, still taken from older clients when `fields`
    /// express it exactly.
    #[serde(default)]
    #[schemars(skip)]
    pub structured_output: Option<Value>,
    /// Percent of matching traces to evaluate. Omit to evaluate every one.
    #[serde(default)]
    #[schemars(range(min = 1, max = 95))]
    pub sample_rate: Option<i64>,
    /// Create the signal paused, so it does not run until enabled. Defaults to false.
    #[serde(default)]
    pub disabled: Option<bool>,
    /// When the signal is evaluated for a trace. Defaults to `rootSpanFinished`.
    #[serde(default)]
    pub trigger: Option<Trigger>,
    /// Conditions a trace must meet, ANDed, as `{"column", "operator", "value"}` objects:
    /// `total_token_count` (eq, ne, gt, gte, lt, lte; number), `status` (eq, ne; "error" |
    /// "success"), `span_names` and `tags` (includes, not_includes; list of names). Omit for
    /// the default (more than 1000 tokens); `[]` runs on every trace.
    #[serde(default)]
    pub filters: Option<Vec<Value>>,
    /// Workspace LLM profile (`list_llm_profiles`) the judge runs on, set together with
    /// `model`. Needed on self-hosted deployments; Laminar Cloud uses its own model and
    /// rejects it.
    #[serde(default)]
    pub llm_profile_id: Option<Uuid>,
    /// One of `llmProfileId`'s models to run the judge with.
    #[serde(default)]
    pub model: Option<String>,
    /// Workspace members the signal's alert emails. An address that isn't a member's is an error.
    /// This is the whole list: you are not added unless you are in it or set `notifyMe`.
    #[serde(default)]
    pub emails: Option<Vec<String>>,
    /// Slack channels the signal's alert posts to, each a channel id or `#name` in the
    /// workspace's connected Slack.
    #[serde(default)]
    pub slack_channels: Option<Vec<String>>,
    /// Whether the signal's alert emails you. Defaults to true when `emails` is omitted. Leave it
    /// out with a project API key, which has no user to notify.
    #[serde(default)]
    pub notify_me: Option<bool>,
}

/// Who the alerts of a new signal notify. A user who names nobody is subscribed, like in the UI;
/// a key (`user_id: None`) that names nobody notifies nobody.
async fn alert_recipients(
    pool: &PgPool,
    http_client: &reqwest::Client,
    project_id: Uuid,
    user_id: Option<Uuid>,
    input: RecipientsInput,
) -> Result<AlertRecipients, CrudError> {
    if !input.is_empty() {
        return Ok(alerts::resolve_recipients(http_client, project_id, user_id, input).await?);
    }
    let email = match user_id {
        Some(user_id) => users::get_user_email(pool, user_id).await?,
        None => None,
    };
    Ok(AlertRecipients {
        emails: email.into_iter().collect(),
        slack_channels: Vec::new(),
    })
}

/// `user_id` is the user creating the signal, or `None` for a project API key.
pub async fn create_signal(
    db: Arc<DB>,
    cache: Arc<Cache>,
    project_id: Uuid,
    user_id: Option<Uuid>,
    http_client: &reqwest::Client,
    mut input: SignalInput,
    clustering_enabled: bool,
) -> Result<SignalResponse, CrudError> {
    let billing = get_workspace_info_for_project_id(db.clone(), cache.clone(), project_id).await?;
    if billing.is_some_and(|b| b.tier_name.is_free()) {
        return Err(CrudError::FreePlan);
    }
    let fields = validate_signal_input(&mut input)?;
    let pool = &db.pool;

    let trigger = input
        .trigger
        .map_or_else(default_trigger, Trigger::normalized);
    let filters = normalize_filters(input.filters.unwrap_or_else(default_filters))?;

    let metadata = build_signal_metadata(input.sample_rate, input.disabled.unwrap_or(false));
    let llm_route =
        resolve_llm_route(pool, project_id, input.llm_profile_id, input.model, true).await?;

    let recipients = RecipientsInput {
        emails: input.emails,
        slack_channels: input.slack_channels,
        notify_me: input.notify_me,
    };
    let recipients = alert_recipients(pool, http_client, project_id, user_id, recipients).await?;

    let (signal, trigger_row) = signals::create_signal_with_alerts(
        pool,
        project_id,
        &input.name,
        &input.prompt,
        &fields,
        &metadata,
        clustering_enabled,
        &recipients,
        &trigger.to_conditions(),
        &Value::Array(filters),
        llm_route.as_ref(),
    )
    .await?;

    invalidate_trigger_cache(&cache, project_id).await;

    let profile_name = llm_profile_name(pool, &signal).await?;
    Ok(SignalResponse::new(signal, Some(trigger_row), profile_name))
}

async fn invalidate_trigger_cache(cache: &Cache, project_id: Uuid) {
    if let Err(e) = cache
        .remove(&format!("{SIGNAL_TRIGGERS_CACHE_KEY}:{project_id}"))
        .await
    {
        log::warn!("failed to invalidate signal trigger cache for {project_id}: {e}");
    }
}

async fn invalidate_signal_name_cache(cache: &Cache, project_id: Uuid, signal_id: Uuid) {
    if let Err(e) = cache
        .remove(&format!("{SIGNAL_NAME_CACHE_KEY}:{project_id}:{signal_id}"))
        .await
    {
        log::warn!("failed to invalidate signal name cache for {project_id}/{signal_id}: {e}");
    }
}

pub async fn get_signal(
    pool: &PgPool,
    project_id: Uuid,
    signal_id: Uuid,
) -> Result<SignalResponse, CrudError> {
    let row = signals::get_signal_row(pool, project_id, signal_id)
        .await
        .map_err(CrudError::Internal)?
        .ok_or(CrudError::SignalNotFound)?;

    let trigger_row = signal_triggers::get_signal_trigger(pool, project_id, signal_id)
        .await
        .map_err(CrudError::Internal)?;

    let profile_name = llm_profile_name(pool, &row).await?;
    Ok(SignalResponse::new(row, trigger_row, profile_name))
}

pub async fn list_signals(
    pool: &PgPool,
    project_id: Uuid,
    name: Option<&str>,
) -> Result<Vec<SignalResponse>, CrudError> {
    let rows = signals::list_signals(pool, project_id, name)
        .await
        .map_err(CrudError::Internal)?;

    let mut triggers = signal_triggers::get_project_signal_triggers(
        pool,
        project_id,
        &rows.iter().map(|row| row.id).collect::<Vec<_>>(),
    )
    .await
    .map_err(CrudError::Internal)?;

    let profile_ids: Vec<Uuid> = rows.iter().filter_map(|row| row.llm_profile_id).collect();
    let profile_names: HashMap<Uuid, String> =
        llm_profiles::get_llm_profile_names(pool, &profile_ids)
            .await
            .map_err(CrudError::Internal)?;

    Ok(rows
        .into_iter()
        .map(|row| {
            let trigger_row = triggers.remove(&row.id);
            let profile_name = row
                .llm_profile_id
                .and_then(|id| profile_names.get(&id).cloned());
            SignalResponse::new(row, trigger_row, profile_name)
        })
        .collect())
}

pub async fn list_signal_versions(
    pool: &PgPool,
    project_id: Uuid,
    signal_id: Uuid,
) -> Result<Vec<SignalVersionResponse>, CrudError> {
    signals::get_signal_row(pool, project_id, signal_id)
        .await?
        .ok_or(CrudError::SignalNotFound)?;

    let rows = signals::list_signal_versions(pool, project_id, signal_id).await?;
    Ok(rows.into_iter().map(SignalVersionResponse::from).collect())
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSignalInput {
    /// New display name; events carry it as `signal_name`. Omit to keep the current one.
    #[serde(default)]
    #[schemars(length(min = 1, max = 255))]
    pub name: Option<String>,
    /// New instruction for the LLM judge. Adds a definition version.
    #[serde(default)]
    pub prompt: Option<String>,
    /// New payload fields, in the shape `create_signal` takes. Replaces every field and adds a
    /// definition version.
    #[serde(default, deserialize_with = "fields::by_name::deserialize_option")]
    #[schemars(with = "Option<fields::by_name::Schema>")]
    pub fields: Option<Vec<Field>>,
    /// Deprecated JSON schema form of `fields`.
    #[serde(default)]
    #[schemars(skip)]
    pub structured_output: Option<Value>,
    // Absent = leave stored; `null` = clear sampling. Plain `Option` collapses both. The MCP
    // `update_signal` tool ignores `null` and clears through `clearSampleRate` instead.
    /// Percent of matching traces to evaluate.
    #[serde(default, deserialize_with = "double_option")]
    #[schemars(range(min = 1, max = 95))]
    pub sample_rate: Option<Option<i64>>,
    /// `true` pauses the signal, `false` resumes it.
    #[serde(default)]
    pub disabled: Option<bool>,
    /// When the signal is evaluated for a trace.
    #[serde(default)]
    pub trigger: Option<Trigger>,
    /// Replaces the trace conditions, in the shape `create_signal` takes; `[]` runs on every
    /// trace.
    #[serde(default)]
    pub filters: Option<Vec<Value>>,
    /// Workspace LLM profile to run the judge on, set together with `model` (self-hosted only).
    #[serde(default)]
    pub llm_profile_id: Option<Uuid>,
    /// One of `llmProfileId`'s models to run the judge with.
    #[serde(default)]
    pub model: Option<String>,
}

pub async fn update_signal(
    pool: &PgPool,
    cache: &Cache,
    project_id: Uuid,
    signal_id: Uuid,
    input: UpdateSignalInput,
) -> Result<SignalResponse, CrudError> {
    let name = input
        .name
        .as_deref()
        .map(validate_signal_name)
        .transpose()?;
    if let Some(prompt) = &input.prompt
        && prompt.trim().is_empty()
    {
        return Err(CrudError::Validation("Prompt is required".to_string()));
    }
    let fields = match resolve_fields(input.fields, input.structured_output)? {
        Some(fields) => {
            check_fields_shape(&fields)?;
            check_stored_field_rules(pool, project_id, signal_id, &fields).await?;
            Some(fields)
        }
        None => None,
    };
    if let Some(Some(rate)) = input.sample_rate {
        validate_sample_rate(rate)?;
    }

    let trigger = match input.trigger {
        Some(trigger) => {
            let trigger = trigger.normalized();
            trigger.validate()?;
            Some(trigger.to_conditions())
        }
        None => None,
    };
    let filters = input
        .filters
        .map(normalize_filters)
        .transpose()?
        .map(Value::Array);

    let patch = TriggerPatch {
        conditions: trigger,
        filters,
    };

    let sample_rate = input.sample_rate.map(|inner| inner.map(|rate| rate as i16));
    let llm_route =
        resolve_llm_route(pool, project_id, input.llm_profile_id, input.model, false).await?;

    let renamed = name.is_some();
    let (updated, trigger_row) = signals::update_signal(
        pool,
        project_id,
        signal_id,
        SignalUpdate {
            name,
            prompt: input.prompt,
            fields,
            sample_rate,
            disabled: input.disabled,
            llm_route,
        },
        patch,
    )
    .await?
    .ok_or(CrudError::SignalNotFound)?;

    invalidate_trigger_cache(cache, project_id).await;
    if renamed {
        invalidate_signal_name_cache(cache, project_id, signal_id).await;
    }

    let profile_name = llm_profile_name(pool, &updated).await?;
    Ok(SignalResponse::new(updated, trigger_row, profile_name))
}

pub async fn delete_signal(
    pool: &PgPool,
    cache: &Cache,
    clickhouse: &clickhouse::Client,
    project_id: Uuid,
    signal_id: Uuid,
) -> Result<SignalResponse, CrudError> {
    let deleted = signals::delete_signal(pool, project_id, signal_id)
        .await
        .map_err(CrudError::Internal)?
        .ok_or(CrudError::SignalNotFound)?;

    invalidate_trigger_cache(cache, project_id).await;
    invalidate_signal_name_cache(cache, project_id, signal_id).await;
    purge_signal_from_clickhouse(clickhouse, project_id, signal_id).await;

    // The row is gone; name lookup still works since profiles outlive signals.
    let profile_name = llm_profile_name(pool, &deleted).await?;
    Ok(SignalResponse::new(deleted, None, profile_name))
}

/// `signal_events` first: `backfill-signal-clusters.ts` reaches `events_to_clusters`
/// only by joining it, so a crash mid-purge cannot resurrect this signal's clusters.
async fn purge_signal_from_clickhouse(
    clickhouse: &clickhouse::Client,
    project_id: Uuid,
    signal_id: Uuid,
) {
    let statements = [
        "DELETE FROM signal_events WHERE project_id = ? AND signal_id = ?",
        "DELETE FROM signal_event_summaries WHERE project_id = ? AND signal_id = ?",
        "DELETE FROM signal_event_clusters WHERE project_id = ? AND signal_id = ?",
    ];

    for statement in statements {
        if let Err(e) = clickhouse
            .query(statement)
            .bind(project_id)
            .bind(signal_id)
            .execute()
            .await
        {
            log::error!("failed to purge signal {signal_id} from ClickHouse: {e:?}");
            return;
        }
    }
}

/// Persist `disabled` only when true; absence means active.
fn build_signal_metadata(sample_rate: Option<i64>, disabled: bool) -> Value {
    let mut map = serde_json::Map::new();
    if let Some(rate) = sample_rate {
        map.insert("sampleRate".to_string(), json!(rate));
    }
    if disabled {
        map.insert("disabled".to_string(), json!(true));
    }
    Value::Object(map)
}

/// `null` → `Some(None)` (clear); omitted → `None` (leave stored).
fn double_option<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<i64>::deserialize(deserializer).map(Some)
}

fn validate_sample_rate(rate: i64) -> Result<(), CrudError> {
    if !(1..=95).contains(&rate) {
        return Err(CrudError::Validation(
            "sampleRate must be between 1 and 95".to_string(),
        ));
    }
    Ok(())
}

fn validate_signal_name(name: &str) -> Result<String, CrudError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CrudError::Validation("Name is required".to_string()));
    }
    if trimmed.chars().count() > SIGNAL_NAME_MAX_LEN {
        return Err(CrudError::Validation(format!(
            "Name must be at most {SIGNAL_NAME_MAX_LEN} characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// `fields`, or the deprecated `structuredOutput` converted to them. `None` when neither is sent.
fn resolve_fields(
    fields: Option<Vec<Field>>,
    structured_output: Option<Value>,
) -> Result<Option<Vec<Field>>, CrudError> {
    match (fields, structured_output) {
        (Some(_), Some(_)) => Err(CrudError::Validation(
            "Send `fields` or `structuredOutput`, not both".to_string(),
        )),
        (Some(fields), None) => Ok(Some(fields::normalize_fields(fields))),
        (None, Some(schema)) => fields::from_json_schema(&schema)
            .map(|f| Some(fields::normalize_fields(f)))
            .map_err(CrudError::Validation),
        (None, None) => Ok(None),
    }
}

fn check_fields_shape(fields: &[Field]) -> Result<(), CrudError> {
    let mut problems = fields::check_fields(fields);
    problems.extend(fields::stored_signal_problems(fields));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CrudError::Validation(problems.join("; ")))
    }
}

/// Signals stored before the limits and the reserved names may break them: they can still be
/// saved with the same fields, and a field they already have keeps its name.
async fn check_stored_field_rules(
    pool: &PgPool,
    project_id: Uuid,
    signal_id: Uuid,
    fields: &[Field],
) -> Result<(), CrudError> {
    let limits = fields::limit_problems(fields);
    if limits.is_empty() && fields::new_reserved_name_problems(fields, &[]).is_empty() {
        return Ok(());
    }
    let stored = signals::get_signal_row(pool, project_id, signal_id)
        .await
        .map_err(CrudError::Internal)?
        .map(|row| row.fields)
        .unwrap_or_default();
    let mut problems = if stored == fields { Vec::new() } else { limits };
    problems.extend(fields::new_reserved_name_problems(fields, &stored));
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CrudError::Validation(problems.join("; ")))
    }
}

fn validate_signal_input(input: &mut SignalInput) -> Result<Vec<Field>, CrudError> {
    input.name = validate_signal_name(&input.name)?;

    if input.prompt.trim().is_empty() {
        return Err(CrudError::Validation("Prompt is required".to_string()));
    }
    if let Some(rate) = input.sample_rate {
        validate_sample_rate(rate)?;
    }
    if let Some(trigger) = &input.trigger {
        trigger.validate()?;
    }
    let fields = resolve_fields(input.fields.take(), input.structured_output.take())?
        .ok_or_else(|| CrudError::Validation("fields is required".to_string()))?;
    check_fields_shape(&fields)?;
    let mut problems = fields::limit_problems(&fields);
    problems.extend(fields::new_reserved_name_problems(&fields, &[]));
    if !problems.is_empty() {
        return Err(CrudError::Validation(problems.join("; ")));
    }
    Ok(fields)
}

pub fn normalize_filters(filters: Vec<Value>) -> Result<Vec<Value>, CrudError> {
    filters.into_iter().map(normalize_filter).collect()
}

fn filter_parts(filter: &Value) -> Result<(&str, &str, Value), CrudError> {
    let obj = filter
        .as_object()
        .ok_or_else(|| CrudError::Validation("Each filter must be an object".to_string()))?;
    let column = obj
        .get("column")
        .and_then(Value::as_str)
        .ok_or_else(|| CrudError::Validation("Filter is missing a column".to_string()))?;
    let operator = obj
        .get("operator")
        .and_then(Value::as_str)
        .ok_or_else(|| CrudError::Validation("Filter is missing an operator".to_string()))?;
    let value = obj.get("value").cloned().unwrap_or(Value::Null);
    Ok((column, operator, value))
}

fn lookup_filter_column(name: &str) -> Result<&'static FilterColumn, CrudError> {
    // Point at the separate field rather than listing filter columns.
    if name == CONDITION_COLUMN_ROOT_SPAN_FINISHED || name == CONDITION_COLUMN_SPAN_NAME {
        return Err(CrudError::Validation(format!(
            "\"{name}\" decides WHEN a signal is evaluated, not whether it runs — set `trigger` instead of a filter"
        )));
    }
    FILTER_COLUMNS
        .iter()
        .find(|c| c.name == name)
        .ok_or_else(|| {
            let names: Vec<&str> = FILTER_COLUMNS.iter().map(|c| c.name).collect();
            CrudError::Validation(format!(
                "Unsupported filter column \"{name}\" (expected {})",
                join_or(&names)
            ))
        })
}

fn join_or(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_string(),
        [a, b] => format!("{a} or {b}"),
        rest => {
            let (last, head) = rest.split_last().unwrap();
            format!("{}, or {last}", head.join(", "))
        }
    }
}

fn normalize_filter(filter: Value) -> Result<Value, CrudError> {
    let (column, operator, value) = filter_parts(&filter)?;
    let spec = lookup_filter_column(column)?;
    if !spec.operators.contains(&operator) {
        return Err(CrudError::Validation(format!(
            "{} operator must be {}",
            spec.name,
            join_or(spec.operators)
        )));
    }
    let normalized_value = normalize_value(spec, value)?;
    Ok(json!({ "column": column, "operator": operator, "value": normalized_value }))
}

fn normalize_value(spec: &FilterColumn, value: Value) -> Result<Value, CrudError> {
    match spec.value {
        ValueRule::FiniteNumber => match &value {
            Value::Number(_) => Ok(value),
            Value::String(s) => {
                // Evaluator `parse::<f64>()` does not trim; "NaN"/"inf" parse as numbers.
                let trimmed = s.trim();
                if trimmed.is_empty() || !trimmed.parse::<f64>().is_ok_and(|v| v.is_finite()) {
                    return Err(CrudError::Validation(format!(
                        "{} value must be a finite number",
                        spec.name
                    )));
                }
                Ok(Value::String(trimmed.to_string()))
            }
            _ => Err(CrudError::Validation(format!(
                "{} value must be a number",
                spec.name
            ))),
        },
        ValueRule::OneOf(allowed) => {
            if !value.as_str().is_some_and(|s| allowed.contains(&s)) {
                return Err(CrudError::Validation(format!(
                    "{} value must be {}",
                    spec.name,
                    allowed
                        .iter()
                        .map(|s| format!("\"{s}\""))
                        .collect::<Vec<_>>()
                        .join(" or ")
                )));
            }
            Ok(value)
        }
        ValueRule::NonBlankList => {
            let Value::Array(items) = &value else {
                return Err(CrudError::Validation(format!(
                    "{} value must be a list of non-blank strings",
                    spec.name
                )));
            };
            let names: Vec<Value> = items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect();
            if names.is_empty() {
                return Err(CrudError::Validation(format!(
                    "{} value must be a list of non-blank strings",
                    spec.name
                )));
            }
            Ok(Value::Array(names))
        }
    }
}

#[cfg(test)]
mod tests;

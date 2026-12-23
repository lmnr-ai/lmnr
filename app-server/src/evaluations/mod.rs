pub mod realtime;

use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use clickhouse::Row;

use crate::{
    ch::{
        evaluation_datapoints::{
            CHEvaluationTrial, ch_insert_evaluation_trials, get_trial_created_ats,
        },
        utils::chrono_to_nanoseconds,
    },
    db::{
        evaluations::is_shared_evaluation,
        trace::{delete_shared_traces, insert_shared_traces},
    },
    utils::json_value_to_string,
};

/// Helper struct for fetching a single trace_id from ClickHouse.
#[derive(Row, serde::Serialize, serde::Deserialize)]
struct TraceIdRow {
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
}

pub const DEFAULT_GROUP_NAME: &str = "default";

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationTrialDatasetLink {
    pub dataset_id: Uuid,
    pub datapoint_id: Uuid,
    pub created_at: DateTime<Utc>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct EvaluationTrialResult {
    pub data: Value,
    #[serde(default)]
    pub index: i32,
    /// Rows sharing a task id within an evaluation are trials of one task.
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub target: Value,
    #[serde(default)]
    pub metadata: Option<HashMap<String, Value>>,
    #[serde(default)]
    pub executor_output: Option<Value>,
    #[serde(default)]
    pub trace_id: Uuid,
    #[serde(default)]
    pub scores: HashMap<String, Option<f64>>,
    #[serde(default)]
    pub dataset_link: Option<EvaluationTrialDatasetLink>,
    /// The eval dataset task version the Trial ran (`datasets_v2`); kept only when valid.
    #[serde(default)]
    pub task_version_hash: Option<String>,
}

/// Check if a serde_json::Value is "falsey" for the purposes of not overwriting.
/// Falsey means: null, empty string, empty object, or empty array.
fn is_falsey_value(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

/// Convert a scores HashMap to a JSON string for ClickHouse.
/// Filters out null-valued scores so that jsonMergePatch (RFC 7396) does not
/// interpret them as deletions. Only scores with actual float values are included.
/// Returns "" if the scores map is empty or all values are None.
fn scores_to_json_string(scores: &HashMap<String, Option<f64>>) -> String {
    let filtered: HashMap<&String, f64> = scores
        .iter()
        .filter_map(|(k, v)| v.map(|val| (k, val)))
        .collect();
    if filtered.is_empty() {
        return String::new();
    }
    json_value_to_string(&serde_json::to_value(filtered).unwrap_or_default())
}

/// Convert a Value to a ClickHouse string, returning "" for falsey values.
fn value_to_ch_string(v: &Value) -> String {
    if is_falsey_value(v) {
        String::new()
    } else {
        json_value_to_string(v)
    }
}

pub async fn insert_evaluation_trials(
    pool: &PgPool,
    clickhouse: clickhouse::Client,
    evaluation_datapoints: Vec<EvaluationTrialResult>,
    evaluation_id: Uuid,
    project_id: Uuid,
    group_name: &String,
) -> Result<Vec<CHEvaluationTrial>> {
    if evaluation_datapoints.is_empty() {
        return Ok(Vec::new());
    }

    if is_shared_evaluation(pool, project_id, evaluation_id).await? {
        insert_shared_traces(
            pool,
            project_id,
            evaluation_datapoints
                .iter()
                .map(|dp| dp.trace_id)
                .collect::<Vec<_>>()
                .as_slice(),
        )
        .await?;
    }

    let ids: Vec<Uuid> = evaluation_datapoints.iter().map(|dp| dp.id).collect();
    let created_ats = get_trial_created_ats(&clickhouse, project_id, evaluation_id, &ids).await?;

    let ch_rows: Vec<CHEvaluationTrial> = evaluation_datapoints
        .into_iter()
        .map(|dp| {
            let created_at = created_ats.get(&dp.id).copied();
            CHEvaluationTrial::from_evaluation_trial_result(
                dp,
                evaluation_id,
                project_id,
                group_name,
                created_at,
            )
        })
        .collect();

    ch_insert_evaluation_trials(clickhouse, ch_rows.as_slice()).await?;

    Ok(ch_rows)
}

/// The changed columns, streamed as a single JSONEachRow record instead of being
/// bound as SQL literals. Borrows the strings so an unbounded executor output is
/// not cloned on its way to ClickHouse.
#[derive(Serialize)]
struct TrialUpdate<'a> {
    trace_id: Uuid,
    updated_at: i64,
    executor_output: &'a str,
    group_id: &'a str,
    scores: &'a str,
}

/// Update a single evaluation Trial using INSERT...SELECT pattern.
/// Only updates trace_id, executor_output, and scores columns.
/// All other columns are preserved from the existing row.
pub async fn update_evaluation_trial(
    pool: &PgPool,
    clickhouse: clickhouse::Client,
    evaluation_id: Uuid,
    project_id: Uuid,
    trial_id: Uuid,
    group_id: &String,
    executor_output: Option<Value>,
    scores: HashMap<String, Option<f64>>,
    trace_id: Option<Uuid>,
) -> Result<UpdatedTrialStrings> {
    // Verify the Trial exists and get its trace_id for shared evaluation handling.
    // `id` is a sort-key column, so PREWHERE on it is safe under FINAL and
    // filters rows before the merge. The primary key does the pruning: this
    // client doesn't send `use_skip_indexes_if_final`, so the bloom filter on
    // (project_id, evaluation_id, id) is unused here on Cloud.
    let existing_row = clickhouse
        .query(
            "SELECT trace_id FROM evaluation_datapoints FINAL PREWHERE id = ?
             WHERE project_id = ? AND evaluation_id = ?",
        )
        .bind(trial_id)
        .bind(project_id)
        .bind(evaluation_id)
        .fetch_optional::<TraceIdRow>()
        .await?;

    let existing_row = existing_row.ok_or(anyhow::anyhow!("Evaluation trial not found"))?;

    if is_shared_evaluation(pool, project_id, evaluation_id).await? {
        match trace_id {
            Some(new_trace_id) if !new_trace_id.is_nil() => {
                if new_trace_id != existing_row.trace_id {
                    delete_shared_traces(pool, project_id, &[existing_row.trace_id]).await?;
                    insert_shared_traces(pool, project_id, &[new_trace_id]).await?;
                }
            }
            _ => {
                // None or nil trace_id: re-mark existing trace as shared
                insert_shared_traces(pool, project_id, &[existing_row.trace_id]).await?;
            }
        }
    }

    let new_trace_id = trace_id.unwrap_or(Uuid::nil());
    let new_executor_output = executor_output
        .as_ref()
        .map(value_to_ch_string)
        .unwrap_or_default();
    let new_scores = scores_to_json_string(&scores);
    let now_nanos = chrono_to_nanoseconds(Utc::now());

    // The existing row MUST exist (verified above). We SELECT from it and override only the
    // columns being updated. ClickHouse empty() detects falsey incoming values (empty string,
    // nil UUID) so the existing value is preserved.
    // The variable-size values arrive through input() as request-body data rather than as SQL
    // literals, which would otherwise be repeated per use and blow past max_query_size. The three
    // UUIDs stay bound in SQL on purpose: moving them into input() would force a join on id and
    // lose the PREWHERE primary-index lookup, scanning the whole table under FINAL.
    let sql = clickhouse
        .query(
            "INSERT INTO evaluation_datapoints (
                id, evaluation_id, project_id, trace_id, updated_at, created_at,
                data, target, metadata, executor_output, `index`, task_id,
                task_version_hash, dataset_id, dataset_datapoint_id,
                dataset_datapoint_created_at, group_id, scores
            )
            SELECT
                existing.id,
                existing.evaluation_id,
                existing.project_id,
                if(empty(incoming.trace_id), existing.trace_id, incoming.trace_id),
                fromUnixTimestamp64Nano(incoming.updated_at, 'UTC'),
                existing.created_at,
                existing.data,
                existing.target,
                existing.metadata,
                if(empty(incoming.executor_output), existing.executor_output, incoming.executor_output),
                existing.`index`,
                existing.task_id,
                existing.task_version_hash,
                existing.dataset_id,
                existing.dataset_datapoint_id,
                existing.dataset_datapoint_created_at,
                incoming.group_id,
                if(empty(incoming.scores),
                    existing.scores,
                    if(notEmpty(existing.scores),
                        jsonMergePatch(existing.scores, incoming.scores),
                        incoming.scores))
            FROM input('trace_id UUID, updated_at Int64, executor_output String, group_id String, scores String') AS incoming
            CROSS JOIN (
                SELECT
                    id, evaluation_id, project_id, trace_id, created_at,
                    data, target, metadata, executor_output, `index`, task_id,
                    task_version_hash, scores,
                    dataset_id, dataset_datapoint_id, dataset_datapoint_created_at
                FROM evaluation_datapoints FINAL
                PREWHERE id = ?
                WHERE project_id = ? AND evaluation_id = ?
            ) AS existing
            FORMAT JSONEachRow",
        )
        .bind(trial_id)
        .bind(project_id)
        .bind(evaluation_id)
        // sql_display() skips the unbound-argument check, so every `?` above must be bound here.
        .sql_display()
        .to_string();

    let payload = serde_json::to_vec(&TrialUpdate {
        trace_id: new_trace_id,
        updated_at: now_nanos,
        executor_output: &new_executor_output,
        group_id,
        scores: &new_scores,
    })?;

    let mut insert = clickhouse.insert_formatted_with(sql);
    async {
        insert.send(payload.into()).await?;
        insert.end().await
    }
    .await
    .map_err(|e| anyhow::anyhow!("Clickhouse evaluation trial update failed: {:?}", e))?;

    Ok(UpdatedTrialStrings {
        executor_output: new_executor_output,
        scores: new_scores,
    })
}

pub struct UpdatedTrialStrings {
    pub executor_output: String,
    pub scores: String,
}

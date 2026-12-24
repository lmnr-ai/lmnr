use std::sync::Arc;

use serde::Serialize;
use uuid::Uuid;

use crate::{
    cache::{Cache, CacheTrait, keys::TRACE_EVALUATION_ID_CACHE_KEY},
    ch::evaluation_datapoints::CHEvaluationTrial,
    pubsub::PubSub,
    realtime::{SseMessage, send_to_key},
};

const TRUNCATE_CHARS: usize = 200;
const TRACE_EVALUATION_ID_TTL_SECONDS: u64 = 86_400;

const TRACE_CACHE_BATCH_SIZE: usize = 500;

fn trace_evaluation_key(project_id: &Uuid, trace_id: &Uuid) -> String {
    format!(
        "{}:{}:{}",
        TRACE_EVALUATION_ID_CACHE_KEY, project_id, trace_id
    )
}

pub async fn cache_trace_evaluation_id(
    cache: &Cache,
    project_id: &Uuid,
    trace_id: &Uuid,
    evaluation_id: &Uuid,
) {
    let key = trace_evaluation_key(project_id, trace_id);
    if let Err(e) = cache
        .insert_with_ttl(&key, *evaluation_id, TRACE_EVALUATION_ID_TTL_SECONDS)
        .await
    {
        log::warn!("Failed to cache evaluation_id for {}: {:?}", key, e);
    }
}

pub async fn lookup_trace_evaluation_id(
    cache: &Cache,
    project_id: &Uuid,
    trace_id: &Uuid,
) -> Option<Uuid> {
    let key = trace_evaluation_key(project_id, trace_id);
    match cache.get::<Uuid>(&key).await {
        Ok(Some(eval_id)) => Some(eval_id),
        Ok(None) => None,
        Err(e) => {
            log::warn!("Failed to read evaluation_id cache for {}: {:?}", key, e);
            None
        }
    }
}

pub async fn cache_inserted_trial_trace_ids(
    cache: Arc<Cache>,
    project_id: &Uuid,
    evaluation_id: &Uuid,
    rows: &[CHEvaluationTrial],
) {
    for chunk in rows.chunks(TRACE_CACHE_BATCH_SIZE) {
        let keys: Vec<_> = chunk
            .iter()
            .filter(|row| !row.trace_id.is_nil())
            .map(|row| trace_evaluation_key(project_id, &row.trace_id))
            .collect();
        let entries: Vec<_> = keys
            .iter()
            .map(|key| (key.as_str(), *evaluation_id))
            .collect();
        if let Err(e) = cache
            .batch_insert_with_ttl(&entries, TRACE_EVALUATION_ID_TTL_SECONDS)
            .await
        {
            log::warn!("Failed to cache trace IDs for evaluation {evaluation_id}: {e:?}");
        }
    }
}

/// Lightweight Trial payload sent over SSE.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RealtimeTrial<'a> {
    id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scores: Option<&'a str>,
}

impl<'a> RealtimeTrial<'a> {
    pub fn from_ch_insert(row: &'a CHEvaluationTrial) -> Self {
        let trace_id = (!row.trace_id.is_nil()).then_some(row.trace_id);
        Self {
            id: row.id,
            index: Some(row.index),
            task_id: Some(&row.task_id),
            trace_id,
            data: non_empty(&row.data).map(|s| clip_str(s, TRUNCATE_CHARS)),
            target: non_empty(&row.target).map(|s| clip_str(s, TRUNCATE_CHARS)),
            metadata: non_empty(&row.metadata),
            output: non_empty(&row.executor_output).map(|s| clip_str(s, TRUNCATE_CHARS)),
            scores: non_empty(&row.scores),
        }
    }

    pub fn from_update_strings(
        trial_id: Uuid,
        trace_id: Option<Uuid>,
        executor_output: &'a str,
        scores: &'a str,
    ) -> Self {
        let trace_id = trace_id.filter(|t| !t.is_nil());
        Self {
            id: trial_id,
            index: None,
            task_id: None,
            trace_id,
            data: None,
            target: None,
            metadata: None,
            output: non_empty(executor_output).map(|s| clip_str(s, TRUNCATE_CHARS)),
            scores: non_empty(scores),
        }
    }
}

pub async fn send_trial_updates(
    pubsub: &PubSub,
    project_id: &Uuid,
    evaluation_id: &Uuid,
    trials: &[RealtimeTrial<'_>],
) {
    if trials.is_empty() {
        return;
    }
    let message = SseMessage {
        // Event and payload names predate Trials; the frontend listens for them.
        event_type: "datapoint_upsert".to_string(),
        data: serde_json::json!({ "datapoints": trials }),
    };
    let key = format!("evaluation_{}", evaluation_id);
    send_to_key(pubsub, project_id, &key, message).await;
}

fn clip_str(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

fn non_empty(s: &str) -> Option<&str> {
    match s.trim() {
        "" | "{}" | "[]" | "null" => None,
        _ => Some(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn clip_str_short_unchanged() {
        assert_eq!(clip_str("hello", TRUNCATE_CHARS), "hello");
    }

    #[test]
    fn clip_str_long_clips_to_max() {
        let s: String = "a".repeat(500);
        assert_eq!(clip_str(&s, TRUNCATE_CHARS).chars().count(), TRUNCATE_CHARS);
    }

    #[test]
    fn clip_str_multibyte_clips_on_char_boundary() {
        // 4-byte char × 250 = 250 chars / 1000 bytes. Clip to 200 chars.
        let s: String = "𝄞".repeat(250);
        let out = clip_str(&s, TRUNCATE_CHARS);
        assert_eq!(out.chars().count(), TRUNCATE_CHARS);
        assert!(out.chars().all(|c| c == '𝄞'));
    }

    #[test]
    fn non_empty_filters_blank_and_empty_json() {
        assert_eq!(non_empty(""), None);
        assert_eq!(non_empty("   "), None);
        assert_eq!(non_empty("{}"), None);
        assert_eq!(non_empty("[]"), None);
        assert_eq!(non_empty("null"), None);
        assert_eq!(non_empty(r#"{"a":1}"#), Some(r#"{"a":1}"#));
    }

    fn sample_row() -> CHEvaluationTrial {
        CHEvaluationTrial {
            id: Uuid::nil(),
            evaluation_id: Uuid::nil(),
            project_id: Uuid::nil(),
            trace_id: Uuid::nil(),
            updated_at: 0,
            created_at: 0,
            data: "{}".into(),
            target: "{}".into(),
            metadata: "{}".into(),
            executor_output: String::new(),
            index: 0,
            dataset_id: Uuid::nil(),
            dataset_datapoint_id: Uuid::nil(),
            dataset_datapoint_created_at: 0,
            group_id: "default".into(),
            scores: r#"{"accuracy":0.9}"#.into(),
            task_id: "0".into(),
            task_version_hash: String::new(),
        }
    }

    #[tokio::test]
    async fn inserted_trials_cache_non_nil_traces_across_batches() {
        let cache = Arc::new(Cache::InMemory(
            crate::cache::in_memory::InMemoryCache::new(None),
        ));
        let project = Uuid::new_v4();
        let evaluation = Uuid::new_v4();
        let mut rows: Vec<_> = (0..=TRACE_CACHE_BATCH_SIZE).map(|_| sample_row()).collect();
        rows[0].trace_id = Uuid::new_v4();
        rows[TRACE_CACHE_BATCH_SIZE].trace_id = Uuid::new_v4();

        cache_inserted_trial_trace_ids(cache.clone(), &project, &evaluation, &rows).await;

        for row in [&rows[0], &rows[TRACE_CACHE_BATCH_SIZE]] {
            assert_eq!(
                lookup_trace_evaluation_id(&cache, &project, &row.trace_id).await,
                Some(evaluation)
            );
        }
        assert_eq!(
            lookup_trace_evaluation_id(&cache, &project, &Uuid::nil()).await,
            None
        );
    }

    #[test]
    fn realtime_trial_serializes_scores_as_passthrough_string() {
        let row = sample_row();
        let dp = RealtimeTrial::from_ch_insert(&row);
        let v = serde_json::to_value(&dp).unwrap();
        // Scores arrive as a single string field — frontend handles flattening.
        assert_eq!(v["scores"], json!(r#"{"accuracy":0.9}"#));
    }

    #[test]
    fn from_ch_insert_omits_nil_trace_id_and_empty_jsonish_fields() {
        let row = sample_row();
        let dp = RealtimeTrial::from_ch_insert(&row);
        let v = serde_json::to_value(&dp).unwrap();
        // Nil trace_id is skipped, empty `{}` data/target/metadata are skipped,
        // empty executor_output is skipped.
        assert!(v.get("traceId").is_none());
        assert!(v.get("data").is_none());
        assert!(v.get("target").is_none());
        assert!(v.get("metadata").is_none());
        assert!(v.get("output").is_none());
        // index and taskId always present on inserts.
        assert_eq!(v["index"], json!(0));
        assert_eq!(v["taskId"], json!("0"));
    }

    #[test]
    fn from_ch_insert_keeps_non_empty_trace_id_and_clips_long_data() {
        let trace_id = Uuid::new_v4();
        let long: String = "a".repeat(500);
        let row = CHEvaluationTrial {
            trace_id,
            data: long.clone(),
            target: long.clone(),
            executor_output: long,
            ..sample_row()
        };
        let dp = RealtimeTrial::from_ch_insert(&row);
        let v = serde_json::to_value(&dp).unwrap();
        assert_eq!(v["traceId"], json!(trace_id.to_string()));
        assert_eq!(v["data"].as_str().unwrap().chars().count(), TRUNCATE_CHARS);
        assert_eq!(
            v["target"].as_str().unwrap().chars().count(),
            TRUNCATE_CHARS
        );
        assert_eq!(
            v["output"].as_str().unwrap().chars().count(),
            TRUNCATE_CHARS
        );
    }

    #[test]
    fn from_update_strings_omits_index_and_static_fields() {
        let id = Uuid::new_v4();
        let dp = RealtimeTrial::from_update_strings(id, None, "", "{}");
        let v = serde_json::to_value(&dp).unwrap();
        assert_eq!(v["id"], json!(id.to_string()));
        assert!(v.get("index").is_none());
        assert!(v.get("taskId").is_none());
        assert!(v.get("traceId").is_none());
        assert!(v.get("data").is_none());
        assert!(v.get("target").is_none());
        assert!(v.get("metadata").is_none());
        assert!(v.get("output").is_none());
        assert!(v.get("scores").is_none());
    }

    #[test]
    fn from_update_strings_filters_nil_trace_id_and_passes_through_scores() {
        let id = Uuid::new_v4();
        let dp =
            RealtimeTrial::from_update_strings(id, Some(Uuid::nil()), r#"{"x":1}"#, r#"{"a":0.5}"#);
        let v = serde_json::to_value(&dp).unwrap();
        assert!(v.get("traceId").is_none());
        assert_eq!(v["output"], json!(r#"{"x":1}"#));
        assert_eq!(v["scores"], json!(r#"{"a":0.5}"#));
    }
}

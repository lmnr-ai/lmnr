//! The custom keys a project's `spans.attributes` and `traces.metadata` carry, sampled from its
//! recent rows. Both columns are opaque JSON strings in the static schema, so a reader of the
//! schema cannot tell which keys exist, or that a question needs a filter on one of them, without
//! first deciding to look. The MCP `get_sql_schema` tool prints these under the two columns.

use std::{collections::HashMap, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{ClickhouseReadonlyClient, SqlQuerySource, run_sql_query};
use crate::{
    access_policy::AccessPolicy,
    cache::{
        Cache, CacheTrait,
        keys::{SQL_OBSERVED_KEYS_CACHE_KEY, SQL_OBSERVED_KEYS_LOCK_CACHE_KEY},
    },
    db::DB,
    query_engine::{QueryEngine, schema::ColumnNote},
};

const CACHE_TTL_SECONDS: u64 = 60 * 60;
/// An empty sample, or one a query failed in, is retried sooner, so a project that just got its
/// first spans does not wait an hour for its keys.
const EMPTY_CACHE_TTL_SECONDS: u64 = 5 * 60;
/// How long a caller waits for a sample. The sample itself runs on and fills the cache.
const MAX_WAIT: Duration = Duration::from_secs(5);
const LOCK_TTL_SECONDS: u64 = 5 * 60;
const LOCK_POLL: Duration = Duration::from_millis(200);

const MAX_SPAN_ATTRIBUTE_KEYS: usize = 30;
const MAX_KEYS_PER_SPAN_TYPE: usize = 10;
const MAX_TRACE_METADATA_KEYS: usize = 20;
const MAX_KEY_CHARS: usize = 80;
const MAX_VALUE_CHARS: usize = 40;
/// A key with at most this many distinct sampled values gets all of them listed. Matches the
/// `topK(6)` in the queries.
const MAX_LISTED_VALUES: u64 = 6;
/// A trace sample smaller than this is retried over a wider time window.
const MIN_SAMPLED_TRACES: u64 = 200;

/// Key statistics over the latest spans plus the latest spans older than an hour, six hours and
/// a day, so that whichever workload ran last does not own the sample. The inner selects pick
/// only `(trace_id, span_id)`: that is what lets them read the start-time projection in order
/// and stop early. `span_type` is not in the projection (the view derives it from `span_kind`)
/// and comes from the primary-key lookup of the picked spans. Each `ORDER BY … LIMIT` sits in a
/// subquery of its `UNION ALL` branch because as the branch itself it fails under lazy
/// materialization (NOT_FOUND_COLUMN_IN_BLOCK) on a project without spans.
///
/// The `('', '')` pair pushed onto every span's keys counts the sampled spans per span type.
const SPAN_ATTRIBUTES_QUERY: &str = "
SELECT
    span_type,
    kv.1 AS key,
    count() AS n,
    uniq(kv.2) AS distinct_values,
    topK(6)(substringUTF8(kv.2, 1, 64)) AS top_values,
    groupUniqArray(JSONType(kv.2)) AS types,
    toUnixTimestamp(max(start_time)) AS latest
FROM (
    SELECT
        span_type,
        start_time,
        arrayJoin(arrayPushFront(JSONExtractKeysAndValuesRaw(attributes), ('', ''))) AS kv
    FROM spans
    WHERE (trace_id, span_id) IN (
        SELECT trace_id, span_id FROM (
            SELECT trace_id, span_id FROM spans ORDER BY start_time DESC LIMIT 2000)
        UNION ALL
        SELECT trace_id, span_id FROM (
            SELECT trace_id, span_id FROM spans WHERE start_time < now() - INTERVAL 1 HOUR
            ORDER BY start_time DESC LIMIT 1000)
        UNION ALL
        SELECT trace_id, span_id FROM (
            SELECT trace_id, span_id FROM spans WHERE start_time < now() - INTERVAL 6 HOUR
            ORDER BY start_time DESC LIMIT 1000)
        UNION ALL
        SELECT trace_id, span_id FROM (
            SELECT trace_id, span_id FROM spans WHERE start_time < now() - INTERVAL 1 DAY
            ORDER BY start_time DESC LIMIT 1000)
    )
)
WHERE NOT startsWith(key, 'lmnr.') AND NOT startsWith(key, 'gen_ai.')
GROUP BY span_type, key
ORDER BY n DESC, key ASC
LIMIT 1000";

/// Key statistics over up to 2000 traces that started in the `window` before `latest`. The
/// explicit bounds matter: `traces` aggregates every trace in its time range before any LIMIT
/// applies, and without bounds that range is the whole project.
fn trace_metadata_query(latest: i64, window: &str) -> String {
    format!(
        "
SELECT
    kv.1 AS key,
    count() AS n,
    uniq(kv.2) AS distinct_values,
    topK(6)(substringUTF8(kv.2, 1, 64)) AS top_values,
    groupUniqArray(JSONType(kv.2)) AS types
FROM (
    SELECT arrayJoin(arrayPushFront(JSONExtractKeysAndValuesRaw(metadata), ('', ''))) AS kv
    FROM (
        SELECT metadata
        FROM traces
        WHERE start_time >= fromUnixTimestamp({latest}) - INTERVAL {window}
            AND start_time <= fromUnixTimestamp({latest}) + INTERVAL 1 SECOND
        LIMIT 2000
    )
)
GROUP BY key
ORDER BY n DESC, key ASC
LIMIT 200"
    )
}

/// One key's statistics as the sampling queries return them. The row with an empty `key` is the
/// counter: its `n` is the number of sampled rows.
#[derive(Debug, Deserialize)]
struct KeyRow {
    #[serde(default)]
    span_type: String,
    key: String,
    n: u64,
    distinct_values: u64,
    /// Raw JSON values, cut to 64 characters.
    top_values: Vec<String>,
    /// ClickHouse `JSONType` names.
    types: Vec<String>,
    /// Unix seconds of the newest span carrying the key. Span rows only.
    #[serde(default)]
    latest: i64,
}

/// The rendered notes for the two columns. Empty text means nothing was sampled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservedKeys {
    span_attributes: String,
    trace_metadata: String,
}

impl ObservedKeys {
    pub fn column_notes(&self) -> [ColumnNote<'_>; 2] {
        [
            ColumnNote {
                table: "spans",
                column: "attributes",
                text: &self.span_attributes,
            },
            ColumnNote {
                table: "traces",
                column: "metadata",
                text: &self.trace_metadata,
            },
        ]
    }

    fn is_empty(&self) -> bool {
        self.span_attributes.is_empty() && self.trace_metadata.is_empty()
    }
}

/// Samples a project's keys. Holds `run_sql_query`'s arguments by value because a sample can
/// outlive the request that asked for it.
pub struct KeySampler {
    pub project_id: Uuid,
    /// The caller's policy. Its trace filters scope the sampled rows, so samples are cached per
    /// policy and never shared between callers who see different traces.
    pub policy: AccessPolicy,
    pub clickhouse_ro: Arc<ClickhouseReadonlyClient>,
    pub query_engine: Arc<QueryEngine>,
    pub http_client: Arc<reqwest::Client>,
    pub db: Arc<DB>,
    pub cache: Arc<Cache>,
}

impl KeySampler {
    /// The project's keys from the cache, else sampled now. Empty when the sample is not ready
    /// within [`MAX_WAIT`] or fails: the keys are an addition to the schema, never a reason to
    /// withhold it.
    pub async fn observed_keys(self) -> ObservedKeys {
        let cache_key = self.cache_key(SQL_OBSERVED_KEYS_CACHE_KEY);
        if let Ok(Some(keys)) = self.cache.get::<ObservedKeys>(&cache_key).await {
            return keys;
        }
        // Spawned so that a caller who stops waiting does not cancel the sample. A project whose
        // sample is slow would otherwise never get its cache filled.
        let sampling = tokio::spawn(self.sample_and_cache(cache_key));
        match tokio::time::timeout(MAX_WAIT, sampling).await {
            Ok(Ok(keys)) => keys,
            Ok(Err(_)) | Err(_) => ObservedKeys::default(),
        }
    }

    fn cache_key(&self, prefix: &str) -> String {
        let policy_hash =
            hex::encode(blake3::hash(self.policy.to_view_arg().as_bytes()).as_bytes());
        format!("{prefix}:{}:{}", self.project_id, &policy_hash[..16])
    }

    async fn sample_and_cache(self, cache_key: String) -> ObservedKeys {
        // One sample per project and policy at a time, across instances: agents that start
        // together call `get_sql_schema` together, and each would run it otherwise.
        let lock_key = self.cache_key(SQL_OBSERVED_KEYS_LOCK_CACHE_KEY);
        let locked = self
            .cache
            .acquire_lock_waiting(&lock_key, LOCK_TTL_SECONDS, MAX_WAIT, LOCK_POLL)
            .await;
        if !matches!(locked, Ok(true)) {
            return ObservedKeys::default();
        }
        let keys = match self.cache.get::<ObservedKeys>(&cache_key).await {
            // Whoever held the lock before sampled it.
            Ok(Some(keys)) => keys,
            Ok(None) | Err(_) => {
                let (keys, complete) = self.sample().await;
                let ttl = if complete && !keys.is_empty() {
                    CACHE_TTL_SECONDS
                } else {
                    EMPTY_CACHE_TTL_SECONDS
                };
                if let Err(e) = self
                    .cache
                    .insert_with_ttl(&cache_key, keys.clone(), ttl)
                    .await
                {
                    log::warn!("Failed to cache sampled keys: {e}");
                }
                keys
            }
        };
        if let Err(e) = self.cache.release_lock(&lock_key).await {
            log::warn!("Failed to release the key sampling lock: {e}");
        }
        keys
    }

    /// The sampled keys, and whether every query behind them ran. A failed query costs only
    /// what it would have added: the span keys survive a failed trace query.
    async fn sample(&self) -> (ObservedKeys, bool) {
        let span_rows = match self.rows(SPAN_ATTRIBUTES_QUERY.to_string()).await {
            Ok(rows) => rows,
            Err(e) => {
                self.warn_failed("span attribute", &e);
                return (ObservedKeys::default(), false);
            }
        };
        // No spans means no traces either, and nothing to anchor the trace window on.
        let Some(latest) = span_rows.iter().map(|row| row.latest).max() else {
            return (ObservedKeys::default(), true);
        };
        let (trace_rows, complete) = self.sample_trace_metadata(latest).await;
        let keys = ObservedKeys {
            span_attributes: render_span_attributes(&span_rows),
            trace_metadata: render_trace_metadata(&trace_rows),
        };
        (keys, complete)
    }

    /// Widens the window until it holds enough traces: an hour is all a busy project can afford
    /// to aggregate, and a quiet one has too few traces in it. Stops at the first window that
    /// fails, since a wider one costs more, and keeps the rows of the one before it.
    async fn sample_trace_metadata(&self, latest: i64) -> (Vec<KeyRow>, bool) {
        let (hour, ran) = self.trace_window(latest, "1 HOUR", Vec::new()).await;
        if !ran || sampled_rows(&hour) >= MIN_SAMPLED_TRACES {
            return (hour, ran);
        }
        let (day, ran) = self.trace_window(latest, "1 DAY", hour).await;
        if !ran || sampled_rows(&day) >= MIN_SAMPLED_TRACES {
            return (day, ran);
        }
        self.trace_window(latest, "30 DAY", day).await
    }

    /// The key rows of `window`, or `narrower` and `false` when its query fails.
    async fn trace_window(
        &self,
        latest: i64,
        window: &str,
        narrower: Vec<KeyRow>,
    ) -> (Vec<KeyRow>, bool) {
        match self.rows(trace_metadata_query(latest, window)).await {
            Ok(rows) => (rows, true),
            Err(e) => {
                self.warn_failed("trace metadata", &e);
                (narrower, false)
            }
        }
    }

    fn warn_failed(&self, what: &str, e: &anyhow::Error) {
        log::warn!(
            "Failed to sample {what} keys of project {}: {e}",
            self.project_id
        );
    }

    async fn rows(&self, query: String) -> anyhow::Result<Vec<KeyRow>> {
        let output = run_sql_query(
            query,
            self.project_id,
            HashMap::new(),
            SqlQuerySource::Public,
            self.policy.clone(),
            self.clickhouse_ro.clone(),
            self.query_engine.clone(),
            self.http_client.clone(),
            self.db.clone(),
            self.cache.clone(),
        )
        .await?;
        Ok(serde_json::from_value(Value::Array(output.rows))?)
    }
}

/// The number of rows a sample covered, from its counter row.
fn sampled_rows(rows: &[KeyRow]) -> u64 {
    rows.iter()
        .find(|row| row.key.is_empty())
        .map_or(0, |row| row.n)
}

fn render_span_attributes(rows: &[KeyRow]) -> String {
    let mut lines = Vec::new();
    let mut budget = MAX_SPAN_ATTRIBUTE_KEYS;
    // Rows arrive ordered by count, so span types come out largest first.
    for counter in rows.iter().filter(|row| row.key.is_empty()) {
        let keys: Vec<&KeyRow> = rows
            .iter()
            .filter(|row| row.span_type == counter.span_type && !row.key.is_empty())
            .collect();
        if keys.is_empty() {
            continue;
        }
        let shown = render_keys(&keys, counter.n, budget.min(MAX_KEYS_PER_SPAN_TYPE));
        budget -= shown.len();
        lines.push(format!(
            "span_type = '{}' ({} sampled)",
            counter.span_type, counter.n
        ));
        lines.extend(shown.iter().map(|line| format!("  {line}")));
        if keys.len() > shown.len() {
            lines.push(format!("  + {} more keys", keys.len() - shown.len()));
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "Keys seen in a sample of this project's recent spans, per span_type (lmnr.* and gen_ai.* \
         keys left out). Each line: key, JSON type, share of the sampled spans of that span_type \
         that carry the key, values seen. Rare keys and values can be missing.\n{}",
        lines.join("\n")
    )
}

fn render_trace_metadata(rows: &[KeyRow]) -> String {
    let sampled = sampled_rows(rows);
    let keys: Vec<&KeyRow> = rows.iter().filter(|row| !row.key.is_empty()).collect();
    let shown = render_keys(&keys, sampled, MAX_TRACE_METADATA_KEYS);
    if shown.is_empty() {
        return String::new();
    }
    let more = if keys.len() > shown.len() {
        format!("\n+ {} more keys", keys.len() - shown.len())
    } else {
        String::new()
    };
    format!(
        "Keys seen in a sample of this project's recent traces. Each line: key, JSON type, share \
         of the {sampled} sampled traces that carry the key, values seen. Rare keys and values \
         can be missing.\n{}{more}",
        shown.join("\n")
    )
}

/// One line per key, most common first, for at most `limit` keys.
fn render_keys(keys: &[&KeyRow], sampled: u64, limit: usize) -> Vec<String> {
    keys.iter()
        .filter(|row| is_printable(&row.key, MAX_KEY_CHARS))
        .take(limit)
        .map(|row| render_key(row, sampled))
        .collect()
}

fn render_key(row: &KeyRow, sampled: u64) -> String {
    let mut types: Vec<&str> = row
        .types
        .iter()
        .filter(|ty| ty.as_str() != "Null")
        .map(|ty| match ty.as_str() {
            "Int64" | "UInt64" => "Int",
            "Double" => "Float",
            other => other,
        })
        .collect();
    types.sort_unstable();
    types.dedup();
    let share = match (row.n * 100).checked_div(sampled) {
        Some(0) => "<1%".to_string(),
        Some(percent) => format!("{}%", percent.min(100)),
        None => "100%".to_string(),
    };
    if types.is_empty() {
        return format!("{} Null {share}", row.key);
    }
    let head = format!("{} {} {share}", row.key, types.join("/"));
    if types.iter().any(|ty| matches!(*ty, "Array" | "Object")) {
        return head;
    }
    let values: Vec<String> = row
        .top_values
        .iter()
        .filter_map(|raw| render_value(raw))
        .collect();
    let all_listed = row.distinct_values <= MAX_LISTED_VALUES
        && !values.is_empty()
        && values.len() == row.top_values.len();
    if all_listed {
        return format!("{head} — {}", values.join(", "));
    }
    // Only the most common value may serve as the example; a later one would misrepresent it.
    match row.top_values.first().and_then(|raw| render_value(raw)) {
        Some(example) => format!("{head} — {} distinct, e.g. {example}", row.distinct_values),
        None => format!("{head} — {} distinct", row.distinct_values),
    }
}

/// A sampled raw JSON value as a SQL literal, or `None` when it is not a short scalar.
fn render_value(raw: &str) -> Option<String> {
    let rendered = match serde_json::from_str::<Value>(raw).ok()? {
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null | Value::Array(_) | Value::Object(_) => return None,
    };
    is_printable(&rendered, MAX_VALUE_CHARS).then_some(rendered)
}

/// Keys and values are the project's own data but land in text an agent reads as the schema, so
/// anything long or multi-line stays out.
fn is_printable(text: &str, max_chars: usize) -> bool {
    text.chars().count() <= max_chars && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::query_engine::{QueryEngineValidationResult, schema::build_schema_prompt};

    fn rows(value: Value) -> Vec<KeyRow> {
        serde_json::from_value(value).unwrap()
    }

    /// The sampling queries go through the validator like anyone's. One it rejects, or whose
    /// trace window it does not pick up, would show only as a missing note or a slow sample.
    #[tokio::test]
    async fn the_sampling_queries_pass_the_validator() {
        let validated = |query: String| async {
            let result = QueryEngine::new()
                .validate_query(query, Uuid::nil(), &AccessPolicy::UNRESTRICTED)
                .await
                .unwrap();
            match result {
                QueryEngineValidationResult::Success {
                    validated_query, ..
                } => validated_query,
                QueryEngineValidationResult::Error { error } => panic!("{error}"),
            }
        };
        let spans = validated(SPAN_ATTRIBUTES_QUERY.to_string()).await;
        assert_eq!(spans.matches("spans_v1(").count(), 5);
        let traces = validated(trace_metadata_query(1796227414, "1 DAY")).await;
        assert!(
            traces.contains(
                "min_start_time = toDateTime64(fromUnixTimestamp(1796227414) - INTERVAL 1 DAY, 9)"
            ),
            "{traces}"
        );
    }

    /// The notes name their columns by string; a renamed column would silently drop them.
    #[test]
    fn notes_land_under_spans_attributes_and_traces_metadata() {
        let keys = ObservedKeys {
            span_attributes: "span note".to_string(),
            trace_metadata: "trace note".to_string(),
        };
        let prompt = build_schema_prompt(&keys.column_notes());
        let lines: Vec<&str> = prompt.lines().collect();
        let line_before = |note: &str| {
            let at = lines
                .iter()
                .position(|line| line.trim() == note)
                .unwrap_or_else(|| panic!("'{note}' is not in the schema"));
            lines[at - 1]
        };
        assert!(line_before("span note").starts_with("  attributes String —"));
        assert!(line_before("trace note").starts_with("  metadata String —"));
    }

    #[test]
    fn span_attribute_keys_are_grouped_by_span_type() {
        let rows = rows(json!([
            {"span_type": "DEFAULT", "key": "", "n": 4000, "distinct_values": 1, "top_values": [""], "types": ["Null"], "latest": 1796227414},
            {"span_type": "DEFAULT", "key": "channel", "n": 1000, "distinct_values": 3, "top_values": ["\"web\"", "\"voice\"", "\"sms\""], "types": ["String"], "latest": 1796227414},
            {"span_type": "TOOL", "key": "", "n": 500, "distinct_values": 1, "top_values": [""], "types": ["Null"], "latest": 1796227000},
            {"span_type": "TOOL", "key": "args", "n": 500, "distinct_values": 480, "top_values": ["{\"q\":\"a\"}"], "types": ["Object"], "latest": 1796227000},
            {"span_type": "TOOL", "key": "requestor", "n": 500, "distinct_values": 2, "top_values": ["\"user\"", "\"assistant\""], "types": ["String"], "latest": 1796227000},
            {"span_type": "TOOL", "key": "tool_call_id", "n": 500, "distinct_values": 500, "top_values": ["\"call_1\"", "\"call_2\""], "types": ["String"], "latest": 1796227000},
            {"span_type": "TOOL", "key": "latency_ms", "n": 250, "distinct_values": 200, "top_values": ["12", "8.5"], "types": ["Double", "Int64"], "latest": 1796227000},
            {"span_type": "TOOL", "key": "retries", "n": 2, "distinct_values": 1, "top_values": ["3"], "types": ["UInt64", "Null"], "latest": 1796227000},
            {"span_type": "LLM", "key": "", "n": 300, "distinct_values": 1, "top_values": [""], "types": ["Null"], "latest": 1796227000}
        ]));
        let note = render_span_attributes(&rows);
        let lines: Vec<&str> = note.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "span_type = 'DEFAULT' (4000 sampled)",
                "  channel String 25% — 'web', 'voice', 'sms'",
                "span_type = 'TOOL' (500 sampled)",
                "  args Object 100%",
                "  requestor String 100% — 'user', 'assistant'",
                "  tool_call_id String 100% — 500 distinct, e.g. 'call_1'",
                "  latency_ms Float/Int 50% — 200 distinct, e.g. 12",
                "  retries Int <1% — 3",
            ]
        );
    }

    #[test]
    fn span_attribute_keys_are_capped_per_span_type_and_in_total() {
        let mut values = Vec::new();
        for span_type in ["DEFAULT", "LLM", "TOOL", "EXECUTOR"] {
            values.push(json!({"span_type": span_type, "key": "", "n": 10, "distinct_values": 1, "top_values": [""], "types": ["Null"]}));
            for i in 0..12 {
                values.push(json!({"span_type": span_type, "key": format!("k{i:02}"), "n": 10, "distinct_values": 1, "top_values": ["true"], "types": ["Bool"]}));
            }
        }
        let note = render_span_attributes(&rows(Value::Array(values)));
        assert_eq!(
            note.matches(" Bool 100% — true").count(),
            MAX_SPAN_ATTRIBUTE_KEYS
        );
        assert_eq!(note.matches("  + 2 more keys").count(), 3);
        assert!(note.ends_with("span_type = 'EXECUTOR' (10 sampled)\n  + 12 more keys"));
    }

    #[test]
    fn trace_metadata_keys_are_listed_with_the_sample_size() {
        let rows = rows(json!([
            {"key": "", "n": 1441, "distinct_values": 1, "top_values": [""], "types": ["Null"]},
            {"key": "customer_id", "n": 1441, "distinct_values": 900, "top_values": ["\"cus_93\""], "types": ["String"]},
            {"key": "env", "n": 1441, "distinct_values": 2, "top_values": ["\"prod\"", "\"staging\""], "types": ["String"]},
            {"key": "experiment", "n": 700, "distinct_values": 2, "top_values": ["{\"arm\":\"b\"}"], "types": ["Object"]}
        ]));
        let note = render_trace_metadata(&rows);
        assert!(note.contains("of the 1441 sampled traces"));
        let lines: Vec<&str> = note.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "customer_id String 100% — 900 distinct, e.g. 'cus_93'",
                "env String 100% — 'prod', 'staging'",
                "experiment Object 48%",
            ]
        );
    }

    #[test]
    fn a_sample_without_custom_keys_renders_nothing() {
        let rows = rows(json!([
            {"span_type": "LLM", "key": "", "n": 300, "distinct_values": 1, "top_values": [""], "types": ["Null"], "latest": 1796227000}
        ]));
        assert_eq!(render_span_attributes(&rows), "");
        assert_eq!(render_trace_metadata(&[]), "");
    }

    #[test]
    fn long_or_multiline_keys_and_values_stay_out() {
        let long_value = format!("\"{}\"", "x".repeat(MAX_VALUE_CHARS));
        let rows = rows(json!([
            {"key": "", "n": 10, "distinct_values": 1, "top_values": [""], "types": ["Null"]},
            {"key": "note", "n": 10, "distinct_values": 2, "top_values": ["\"ok\"", "\"line one\\nline two\""], "types": ["String"]},
            {"key": "prompt", "n": 10, "distinct_values": 2, "top_values": [long_value, "\"short\""], "types": ["String"]},
            {"key": "cut", "n": 10, "distinct_values": 1, "top_values": ["\"a value that was cut by the query at 64 characters and so does no"], "types": ["String"]},
            {"key": "it's", "n": 10, "distinct_values": 1, "top_values": ["\"it's\""], "types": ["String"]},
            {"key": "multi\nline", "n": 10, "distinct_values": 1, "top_values": ["1"], "types": ["Int64"]},
            {"key": "k".repeat(MAX_KEY_CHARS + 1), "n": 10, "distinct_values": 1, "top_values": ["1"], "types": ["Int64"]}
        ]));
        let note = render_trace_metadata(&rows);
        let lines: Vec<&str> = note.lines().skip(1).collect();
        assert_eq!(
            lines,
            [
                "note String 100% — 2 distinct, e.g. 'ok'",
                "prompt String 100% — 2 distinct",
                "cut String 100% — 1 distinct",
                "it's String 100% — 'it\\'s'",
                "+ 2 more keys",
            ]
        );
    }
}

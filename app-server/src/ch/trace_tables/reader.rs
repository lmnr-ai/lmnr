//! The Rust resolver of the per-trace tables. Readers fetch one trace's rows
//! and assemble them in code:
//!
//! - [`TraceReader::spans`] (query A): every span without payloads or
//!   `attributes` — metadata, promoted attribute columns, hash lists and
//!   `foreign_refs`. Enough to build a tree and decide which payloads to read.
//! - [`TraceReader::payloads`] (query B): stored `input` / `output` of chosen
//!   spans; a preview for an offloaded field ([`TraceReader::large_payloads`]
//!   restores it).
//! - [`TraceReader::content`] (query C): `trace_content` rows for chosen
//!   hashes, under this trace or the earlier traces `foreign_refs` names.
//!
//! Every query is scoped by `(project_id, trace_id)`, bounded by the trace's
//! window from `traces_agg`, and reads with `FINAL`: a redelivered batch or an
//! unmerged race never shows twice, and on a trace-scoped read `FINAL` only
//! merges the few granules the key and the bloom filter select.
//!
//! Rows come back as stored: no PII policy is applied, so this serves system
//! readers (signals) only until a masking reader is added.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use clickhouse::{Row, query::Query};
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    ch::utils::{hash_uuid_map, uuid_vec},
    env,
    traces::dedup::ContentHash,
};

/// Padding on the `traces_agg` window. Every span starts inside its trace's
/// `[min(start), max(end)]`, so this only absorbs rounding.
const WINDOW_PADDING_NS: i64 = 60 * 1_000_000_000;

/// Inclusive `start_time` bounds, in nanoseconds, for rows of one or more traces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceWindow {
    pub start_ns: i64,
    pub end_ns: i64,
}

impl TraceWindow {
    /// For a trace `traces_agg` doesn't know yet: correct, just unpruned.
    pub const UNBOUNDED: TraceWindow = TraceWindow {
        start_ns: 0,
        end_ns: i64::MAX,
    };

    fn padded(start_ns: i64, end_ns: i64) -> Self {
        Self {
            start_ns: start_ns.saturating_sub(WINDOW_PADDING_NS),
            end_ns: end_ns.max(start_ns).saturating_add(WINDOW_PADDING_NS),
        }
    }

    fn union(self, other: TraceWindow) -> Self {
        Self {
            start_ns: self.start_ns.min(other.start_ns),
            end_ns: self.end_ns.max(other.end_ns),
        }
    }
}

#[derive(Row, Deserialize)]
struct TraceWindowRow {
    #[serde(with = "clickhouse::serde::uuid")]
    id: Uuid,
    start_ns: i64,
    end_ns: i64,
}

/// Padded windows of the given traces. Traces with no `traces_agg` row are absent.
pub async fn trace_windows(
    client: &clickhouse::Client,
    project_id: Uuid,
    trace_ids: &[Uuid],
) -> Result<HashMap<Uuid, TraceWindow>> {
    if trace_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = client
        .query(
            "SELECT id,
                    toUnixTimestamp64Nano(min(start_time)) AS start_ns,
                    toUnixTimestamp64Nano(max(end_time)) AS end_ns
             FROM traces_agg
             WHERE project_id = {project_id:UUID} AND id IN {trace_ids:Array(UUID)}
             GROUP BY id",
        )
        .param("project_id", project_id)
        .param("trace_ids", trace_ids)
        .fetch_all::<TraceWindowRow>()
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.id, TraceWindow::padded(row.start_ns, row.end_ns)))
        .collect())
}

/// Query A's row: one span without payloads or `attributes`. `events` holds
/// the span's events only when `has_exception`; otherwise it is empty.
// Signals reads a subset; the rest is for the trace view, agent and ATIF
// readers that move onto this resolver next.
#[allow(dead_code)]
#[derive(Row, Deserialize, Debug, Clone)]
pub struct TraceSpanRow {
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    #[serde(with = "clickhouse::serde::uuid")]
    pub parent_span_id: Uuid,
    pub name: String,
    /// Wire value of `Into<u8> for SpanType`.
    pub span_type: i8,
    /// `crate::ch::trace_spans::STATUS_SUCCESS` or `STATUS_ERROR`.
    pub status: i8,
    pub start_time: i64,
    pub end_time: i64,
    pub session_id: String,
    pub request_model: String,
    pub response_model: String,
    pub model: String,
    pub provider: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub reasoning_tokens: u64,
    pub input_cost: f64,
    pub output_cost: f64,
    pub total_cost: f64,
    pub path: Vec<String>,
    #[serde(with = "uuid_vec")]
    pub ids_path: Vec<Uuid>,
    pub tags: Vec<String>,
    pub prompt_hash: String,
    pub agent_hash: String,
    pub has_browser_session: bool,
    pub tool_name: String,
    pub tool_call_id: String,
    pub has_exception: bool,
    pub finish_reason: String,
    pub events: Vec<(i64, String, String)>,
    pub input_message_hashes: Vec<ContentHash>,
    /// Role per input hash (`prompt_hash::Role`), empty when unknown.
    pub input_message_roles: Vec<i8>,
    pub output_message_hashes: Vec<ContentHash>,
    pub tool_definitions_hash: ContentHash,
    #[serde(with = "hash_uuid_map")]
    pub foreign_refs: Vec<(ContentHash, Uuid)>,
    pub input_offloaded: bool,
    pub output_offloaded: bool,
}

impl TraceSpanRow {
    /// The trace whose `trace_content` holds `hash` for this span.
    pub fn content_owner(&self, trace_id: Uuid, hash: &ContentHash) -> Uuid {
        self.foreign_refs
            .iter()
            .find(|(h, _)| h == hash)
            .map(|(_, owner)| *owner)
            .unwrap_or(trace_id)
    }
}

/// Column list of [`TraceSpanRow`], in its field order (RowBinary is positional).
pub(super) const SPAN_ROW_COLUMNS: &str = "
    span_id, parent_span_id, name, span_type, status, start_time, end_time, session_id,
    request_model, response_model, model, provider,
    input_tokens, output_tokens, total_tokens,
    cache_read_input_tokens, cache_creation_input_tokens, reasoning_tokens,
    input_cost, output_cost, total_cost,
    path, ids_path, tags, prompt_hash, agent_hash, has_browser_session,
    tool_name, tool_call_id, has_exception, finish_reason,
    if(has_exception, events, CAST([], 'Array(Tuple(timestamp Int64, name String, attributes String))')) AS events,
    input_message_hashes, input_message_roles, output_message_hashes, tool_definitions_hash,
    foreign_refs, input_offloaded, output_offloaded";

/// Which stored payloads [`TraceReader::payloads`] returns; the other comes
/// back empty.
#[derive(Clone, Copy, Debug)]
pub struct PayloadFields {
    pub input: bool,
    pub output: bool,
}

#[derive(Row, Deserialize, Debug, Clone, Default)]
pub struct SpanPayloads {
    #[serde(with = "clickhouse::serde::uuid")]
    pub span_id: Uuid,
    pub input: String,
    pub output: String,
}

#[derive(Row, Deserialize)]
struct ContentRow {
    #[serde(with = "clickhouse::serde::uuid")]
    trace_id: Uuid,
    content_hash: ContentHash,
    content: String,
}

#[derive(Row, Deserialize)]
struct LargePayloadRow {
    #[serde(with = "clickhouse::serde::uuid")]
    span_id: Uuid,
    is_output: bool,
    content: String,
}

/// Hashes to fetch, grouped by the trace that owns their row.
#[derive(Default, Debug)]
pub struct ContentRefs {
    by_owner: HashMap<Uuid, HashSet<ContentHash>>,
}

impl ContentRefs {
    pub fn add(&mut self, trace_id: Uuid, row: &TraceSpanRow, hashes: &[ContentHash]) {
        for hash in hashes {
            self.by_owner
                .entry(row.content_owner(trace_id, hash))
                .or_default()
                .insert(*hash);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.by_owner.values().all(HashSet::is_empty)
    }
}

/// Fetched content, keyed by owner trace and hash.
#[derive(Default, Debug)]
pub struct TraceContent {
    rows: HashMap<(Uuid, ContentHash), String>,
}

impl TraceContent {
    /// A message array as `spans_v0` reconstructs it: the stored JSON of each
    /// hash, comma-joined in brackets, with `null` for a missing row.
    pub fn rebuild(&self, trace_id: Uuid, row: &TraceSpanRow, hashes: &[ContentHash]) -> String {
        let parts: Vec<&str> = hashes
            .iter()
            .map(|hash| {
                self.rows
                    .get(&(row.content_owner(trace_id, hash), *hash))
                    .map(String::as_str)
                    .unwrap_or("null")
            })
            .collect();
        format!("[{}]", parts.join(","))
    }
}

/// Skip indexes stay on under `FINAL` (ClickHouse Cloud's compatibility level
/// turns them off). Non-exact mode is sound because every version of a row has
/// the same `trace_id`, the only indexed column these reads filter on.
fn final_read(query: Query) -> Query {
    if env::sql::SKIP_INDEXES_IF_FINAL.get() {
        query
            .with_setting("use_skip_indexes_if_final", "1")
            .with_setting("use_skip_indexes_if_final_exact_mode", "0")
    } else {
        query
    }
}

/// Reads one trace from the per-trace tables.
#[derive(Clone)]
pub struct TraceReader {
    client: clickhouse::Client,
    project_id: Uuid,
    trace_id: Uuid,
    window: TraceWindow,
}

impl TraceReader {
    /// Resolves the trace's window from `traces_agg`, or reads unbounded when
    /// it has no row yet.
    pub async fn new(client: clickhouse::Client, project_id: Uuid, trace_id: Uuid) -> Result<Self> {
        let window = trace_windows(&client, project_id, &[trace_id])
            .await?
            .remove(&trace_id)
            .unwrap_or(TraceWindow::UNBOUNDED);
        Ok(Self::with_window(client, project_id, trace_id, window))
    }

    pub fn with_window(
        client: clickhouse::Client,
        project_id: Uuid,
        trace_id: Uuid,
        window: TraceWindow,
    ) -> Self {
        Self {
            client,
            project_id,
            trace_id,
            window,
        }
    }

    fn trace_query(&self, sql: &str) -> Query {
        final_read(self.client.query(sql))
            .param("project_id", self.project_id)
            .param("trace_id", self.trace_id)
            .param("start_ns", self.window.start_ns)
            .param("end_ns", self.window.end_ns)
    }

    /// Query A: every span of the trace, `start_time` ascending.
    pub async fn spans(&self) -> Result<Vec<TraceSpanRow>> {
        let sql = format!(
            "SELECT {SPAN_ROW_COLUMNS}
             FROM trace_spans FINAL
             WHERE project_id = {{project_id:UUID}}
               AND trace_id = {{trace_id:UUID}}
               AND start_time >= fromUnixTimestamp64Nano({{start_ns:Int64}})
               AND start_time <= fromUnixTimestamp64Nano({{end_ns:Int64}})
             ORDER BY start_time ASC, span_id ASC"
        );
        Ok(self.trace_query(&sql).fetch_all().await?)
    }

    /// Query B: stored `input` / `output` of the given spans.
    pub async fn payloads(
        &self,
        span_ids: &[Uuid],
        fields: PayloadFields,
    ) -> Result<HashMap<Uuid, SpanPayloads>> {
        if span_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<SpanPayloads> = self
            .trace_query(
                "SELECT span_id,
                        if({with_input:Bool}, input, '') AS input,
                        if({with_output:Bool}, output, '') AS output
                 FROM trace_spans FINAL
                 WHERE project_id = {project_id:UUID}
                   AND trace_id = {trace_id:UUID}
                   AND start_time >= fromUnixTimestamp64Nano({start_ns:Int64})
                   AND start_time <= fromUnixTimestamp64Nano({end_ns:Int64})
                   AND span_id IN {span_ids:Array(UUID)}",
            )
            .param("span_ids", span_ids)
            .param("with_input", fields.input)
            .param("with_output", fields.output)
            .fetch_all()
            .await?;
        Ok(rows.into_iter().map(|row| (row.span_id, row)).collect())
    }

    /// Query C: content rows for `refs`. Rows owned by earlier traces are
    /// bounded by those traces' own windows.
    pub async fn content(&self, refs: &ContentRefs) -> Result<TraceContent> {
        if refs.is_empty() {
            return Ok(TraceContent::default());
        }
        let owners: Vec<Uuid> = refs.by_owner.keys().copied().collect();
        let foreign: Vec<Uuid> = owners
            .iter()
            .copied()
            .filter(|owner| *owner != self.trace_id)
            .collect();
        let mut window = self.window;
        if !foreign.is_empty() {
            let windows = trace_windows(&self.client, self.project_id, &foreign).await?;
            for owner in &foreign {
                window = window.union(
                    windows
                        .get(owner)
                        .copied()
                        .unwrap_or(TraceWindow::UNBOUNDED),
                );
            }
        }
        let hashes: Vec<String> = refs
            .by_owner
            .values()
            .flatten()
            .collect::<HashSet<_>>()
            .into_iter()
            .map(hex::encode)
            .collect();

        let rows: Vec<ContentRow> = final_read(self.client.query(
            "SELECT trace_id, content_hash, content
             FROM trace_content FINAL
             WHERE project_id = {project_id:UUID}
               AND trace_id IN {owners:Array(UUID)}
               AND start_time >= fromUnixTimestamp64Nano({start_ns:Int64})
               AND start_time <= fromUnixTimestamp64Nano({end_ns:Int64})
               AND content_hash IN arrayMap(h -> toFixedString(unhex(h), 32), {hashes:Array(String)})",
        ))
        .param("project_id", self.project_id)
        .param("owners", &owners)
        .param("start_ns", window.start_ns)
        .param("end_ns", window.end_ns)
        .param("hashes", &hashes)
        .fetch_all()
        .await?;

        let wanted = |row: &ContentRow| {
            refs.by_owner
                .get(&row.trace_id)
                .is_some_and(|hashes| hashes.contains(&row.content_hash))
        };
        Ok(TraceContent {
            rows: rows
                .into_iter()
                .filter(wanted)
                .map(|row| ((row.trace_id, row.content_hash), row.content))
                .collect(),
        })
    }

    /// Full values of offloaded payloads, keyed by `(span_id, is_output)`.
    pub async fn large_payloads(
        &self,
        keys: &[(Uuid, bool)],
    ) -> Result<HashMap<(Uuid, bool), String>> {
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        let span_ids: Vec<Uuid> = keys
            .iter()
            .map(|(span_id, _)| *span_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let rows: Vec<LargePayloadRow> = self
            .trace_query(
                "SELECT span_id, is_output, content
                 FROM spans_large_io FINAL
                 WHERE project_id = {project_id:UUID}
                   AND trace_id = {trace_id:UUID}
                   AND start_time >= fromUnixTimestamp64Nano({start_ns:Int64})
                   AND start_time <= fromUnixTimestamp64Nano({end_ns:Int64})
                   AND span_id IN {span_ids:Array(UUID)}",
            )
            .param("span_ids", &span_ids)
            .fetch_all()
            .await?;
        let wanted: HashSet<&(Uuid, bool)> = keys.iter().collect();
        Ok(rows
            .into_iter()
            .filter(|row| wanted.contains(&(row.span_id, row.is_output)))
            .map(|row| ((row.span_id, row.is_output), row.content))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(foreign_refs: Vec<(ContentHash, Uuid)>) -> TraceSpanRow {
        TraceSpanRow {
            span_id: Uuid::new_v4(),
            parent_span_id: Uuid::nil(),
            name: String::new(),
            span_type: 1,
            status: 0,
            start_time: 0,
            end_time: 0,
            session_id: String::new(),
            request_model: String::new(),
            response_model: String::new(),
            model: String::new(),
            provider: String::new(),
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
            cache_read_input_tokens: 0,
            cache_creation_input_tokens: 0,
            reasoning_tokens: 0,
            input_cost: 0.0,
            output_cost: 0.0,
            total_cost: 0.0,
            path: Vec::new(),
            ids_path: Vec::new(),
            tags: Vec::new(),
            prompt_hash: String::new(),
            agent_hash: String::new(),
            has_browser_session: false,
            tool_name: String::new(),
            tool_call_id: String::new(),
            has_exception: false,
            finish_reason: String::new(),
            events: Vec::new(),
            input_message_hashes: Vec::new(),
            input_message_roles: Vec::new(),
            output_message_hashes: Vec::new(),
            tool_definitions_hash: [0; 32],
            foreign_refs,
            input_offloaded: false,
            output_offloaded: false,
        }
    }

    #[test]
    fn rebuild_resolves_foreign_refs_and_marks_missing_rows_null() {
        let trace_id = Uuid::new_v4();
        let earlier = Uuid::new_v4();
        let span = row(vec![([2; 32], earlier)]);
        let content = TraceContent {
            rows: HashMap::from([
                ((trace_id, [1; 32]), r#"{"role":"system"}"#.to_string()),
                ((earlier, [2; 32]), r#"{"role":"user"}"#.to_string()),
            ]),
        };
        assert_eq!(
            content.rebuild(trace_id, &span, &[[1; 32], [2; 32], [3; 32]]),
            r#"[{"role":"system"},{"role":"user"},null]"#
        );

        let mut refs = ContentRefs::default();
        refs.add(trace_id, &span, &[[1; 32], [2; 32]]);
        assert!(refs.by_owner[&trace_id].contains(&[1; 32]));
        assert!(refs.by_owner[&earlier].contains(&[2; 32]));
    }

    #[test]
    fn windows_pad_and_union() {
        let a = TraceWindow::padded(100 * WINDOW_PADDING_NS, 101 * WINDOW_PADDING_NS);
        assert_eq!(a.start_ns, 99 * WINDOW_PADDING_NS);
        assert_eq!(a.end_ns, 102 * WINDOW_PADDING_NS);
        let b = TraceWindow::padded(10 * WINDOW_PADDING_NS, 0);
        assert_eq!(b.end_ns, 11 * WINDOW_PADDING_NS, "end never precedes start");
        assert_eq!(a.union(b).start_ns, 9 * WINDOW_PADDING_NS);
        assert_eq!(TraceWindow::UNBOUNDED.union(a), TraceWindow::UNBOUNDED);
    }
}

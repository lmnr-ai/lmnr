//! A LangSmith trace's runs -> one imported trace, built the way the Python
//! SDK's LangSmith bridge builds spans (`bridges/langsmith/runs.py`): span id
//! = FNV-1a of the run id, glue runs skipped with their children moved up,
//! the root of a LangChain run tree recorded as an agent.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::translate::{
    agent_attributes, association_attributes, exception_attributes, input_attributes, is_glue_run,
    is_langchain_run, is_llm, output_attributes, request_attributes, response_attributes,
    span_type, tool_attributes, usage, usage_attributes,
};
use crate::trace_imports::{
    attributes::{ASSOCIATION_SESSION_ID, SPAN_BRIDGE_NAME, SPAN_TYPE},
    trace::{ImportedEvent, ImportedSpan, ImportedTrace},
};

/// The run a span came from, to find it in LangSmith.
const LANGSMITH_RUN_ID: &str = "langsmith.run.id";
const LANGSMITH_RUN_TYPE: &str = "langsmith.run.type";
/// A run that had not ended when it was imported; its span ends where it
/// started.
const LANGSMITH_RUN_INCOMPLETE: &str = "langsmith.run.incomplete";
const BRIDGE_NAME: &str = "langsmith";

/// A run as `GET /api/v2/traces/{trace_id}/runs` returns it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Run {
    pub id: String,
    #[serde(default)]
    pub parent_run_ids: Option<Vec<String>>,
    #[serde(default)]
    pub dotted_order: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub run_type: Option<String>,
    #[serde(default)]
    pub start_time: Option<String>,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub inputs: Value,
    #[serde(default)]
    pub outputs: Value,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub extra: Value,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub tags: Value,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub prompt_tokens: Option<f64>,
    #[serde(default)]
    pub completion_tokens: Option<f64>,
    #[serde(default)]
    pub total_tokens: Option<f64>,
}

impl Run {
    fn parent_run_id(&self) -> Option<&str> {
        self.parent_run_ids
            .as_ref()
            .and_then(|ids| ids.last())
            .map(String::as_str)
    }

    /// The API returns metadata at the top level; the SDK sent it in
    /// `extra.metadata`, where the bridge reads it. Top-level keys win.
    fn metadata(&self) -> Value {
        let mut merged = self
            .extra
            .get("metadata")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(metadata) = self.metadata.as_object() {
            merged.extend(metadata.clone());
        }
        Value::Object(merged)
    }
}

/// 64-bit FNV-1a of the text's lowercase UTF-8 bytes, never 0 (an invalid
/// OTel id). Same values as the Python and TS SDKs' `fnv1a_64`, so a trace
/// recorded live through the bridge and imported later gets the same ids.
pub fn fnv1a_64(text: &str) -> u64 {
    const OFFSET: u64 = 0xCBF2_9CE4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    let hash = text.to_lowercase().bytes().fold(OFFSET, |hash, byte| {
        (hash ^ byte as u64).wrapping_mul(PRIME)
    });
    hash.max(1)
}

/// The LangSmith trace UUID as the Laminar trace id.
pub fn trace_id_for(trace_id: &str) -> Uuid {
    Uuid::parse_str(trace_id)
        .ok()
        .filter(|id| !id.is_nil())
        .unwrap_or_else(|| Uuid::from_u128(fnv1a_64(trace_id) as u128))
}

fn parse_time(value: Option<&str>) -> Option<DateTime<Utc>> {
    let value = value?;
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
                .ok()
                .map(|time| time.and_utc())
        })
}

/// Where a run sits in the tree; a skipped glue run takes its parent's place.
struct Node {
    span_id: u64,
    is_langchain: bool,
}

pub fn build_trace(trace_id: Uuid, mut runs: Vec<Run>) -> ImportedTrace {
    // A child's dotted order extends its parent's, so this puts every parent
    // before its children.
    runs.sort_by(|a, b| {
        (a.dotted_order.as_deref(), a.start_time.as_deref())
            .cmp(&(b.dotted_order.as_deref(), b.start_time.as_deref()))
    });
    let mut nodes: HashMap<String, Node> = HashMap::new();
    let mut spans = Vec::with_capacity(runs.len());
    for run in &runs {
        let run_id = run.id.to_lowercase();
        let name = run.name.clone().unwrap_or_else(|| "run".to_string());
        let is_langchain = is_langchain_run(&run.extra);
        let parent = run
            .parent_run_id()
            .and_then(|id| nodes.get(&id.to_lowercase()));
        // A parent missing from the trace (deleted, or past the run cap)
        // keeps the id it would have had.
        let parent_span_id = parent
            .map(|node| node.span_id)
            .or(run.parent_run_id().map(fnv1a_64));

        // The root of a LangChain run tree (a graph or chain, maybe called
        // from a `@traceable`) is where the LangChain instrumentation's root
        // run would be: kept even if it is glue, and an agent.
        let langchain_root = is_langchain && !parent.is_some_and(|node| node.is_langchain);
        if let Some(parent) = parent
            && !langchain_root
            && is_glue_run(&name, &run.tags, is_langchain)
        {
            let node = Node {
                span_id: parent.span_id,
                is_langchain: parent.is_langchain,
            };
            nodes.insert(run_id, node);
            continue;
        }
        let span_id = fnv1a_64(&run_id);
        nodes.insert(
            run_id.clone(),
            Node {
                span_id,
                is_langchain,
            },
        );
        spans.push(build_span(
            run,
            &run_id,
            name,
            span_id,
            parent_span_id,
            langchain_root,
        ));
    }
    ImportedTrace { trace_id, spans }
}

fn build_span(
    run: &Run,
    run_id: &str,
    name: String,
    span_id: u64,
    parent_span_id: Option<u64>,
    langchain_root: bool,
) -> ImportedSpan {
    let run_type = run.run_type.as_deref().unwrap_or_default().to_lowercase();
    let metadata = run.metadata();
    let invocation_params = run
        .extra
        .get("invocation_params")
        .cloned()
        .unwrap_or_default();
    let is_langchain = is_langchain_run(&run.extra);

    let mut attributes = Map::new();
    attributes.insert(SPAN_TYPE.to_string(), json!(span_type(&run_type)));
    attributes.insert(SPAN_BRIDGE_NAME.to_string(), json!(BRIDGE_NAME));
    attributes.insert(LANGSMITH_RUN_ID.to_string(), json!(run_id));
    if !run_type.is_empty() {
        attributes.insert(LANGSMITH_RUN_TYPE.to_string(), json!(run_type));
    }
    attributes.extend(input_attributes(
        &run_type,
        &run.inputs,
        &invocation_params,
        is_langchain,
    ));
    attributes.extend(output_attributes(&run_type, &run.outputs, is_langchain));
    if is_llm(&run_type) {
        attributes.extend(request_attributes(
            &run.inputs,
            &metadata,
            &invocation_params,
        ));
        attributes.extend(response_attributes(&run.outputs));
        // LangSmith's own counts when the payload carries none (no usage, or
        // a `usage_metadata` with costs only).
        let mut usage = usage(&run.outputs, &metadata).unwrap_or_default();
        if usage.input_tokens.is_none()
            && usage.output_tokens.is_none()
            && usage.total_tokens.is_none()
        {
            usage.input_tokens = run.prompt_tokens.filter(|t| *t > 0.0);
            usage.output_tokens = run.completion_tokens.filter(|t| *t > 0.0);
            usage.total_tokens = run.total_tokens.filter(|t| *t > 0.0);
        }
        attributes.extend(usage_attributes(&usage));
    }
    attributes.extend(tool_attributes(&run_type, &name, &run.extra));
    attributes.extend(association_attributes(&metadata, &run.tags));
    if let Some(thread_id) = run.thread_id.as_deref().filter(|id| !id.is_empty()) {
        attributes
            .entry(ASSOCIATION_SESSION_ID)
            .or_insert_with(|| json!(thread_id));
    }
    attributes.extend(agent_attributes(
        &run_type,
        &name,
        run_id,
        is_langchain,
        langchain_root,
    ));

    let start_time = parse_time(run.start_time.as_deref()).unwrap_or_default();
    let end_time = match parse_time(run.end_time.as_deref()) {
        Some(end_time) => end_time.max(start_time),
        None => {
            attributes.insert(LANGSMITH_RUN_INCOMPLETE.to_string(), json!(true));
            start_time
        }
    };
    let mut events = Vec::new();
    if let Some(error) = run.error.as_deref().filter(|e| !e.is_empty()) {
        // Laminar marks a span failed by its `exception` event.
        let exception = exception_attributes(error);
        let error_type = exception["exception.type"]
            .as_str()
            .and_then(|t| t.rsplit('.').next())
            .unwrap_or("Error")
            .to_string();
        attributes.insert("error.type".to_string(), json!(error_type));
        events.push(ImportedEvent {
            name: "exception".to_string(),
            time: end_time,
            attributes: exception,
        });
    }
    ImportedSpan {
        span_id,
        parent_span_id,
        name,
        start_time,
        end_time,
        attributes,
        events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Equal as the ingested values compare: JSON text by its parsed value
    /// (the Python SDK's `json_dumps` spaces it differently), numbers by value.
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::String(a), Value::String(b)) if a != b => {
                match (
                    serde_json::from_str::<Value>(a),
                    serde_json::from_str::<Value>(b),
                ) {
                    (Ok(a), Ok(b)) => a == b,
                    _ => false,
                }
            }
            (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
            _ => a == b,
        }
    }

    fn hex_id(value: &Value) -> Option<u64> {
        value
            .as_str()
            .map(|id| u64::from_str_radix(id, 16).unwrap())
    }

    /// Every recorded integration imports into the spans the live bridge
    /// builds from the same runs.
    #[test]
    fn imports_match_the_python_bridge() {
        let fixtures: Map<String, Value> =
            serde_json::from_str(include_str!("testdata/bridge_parity.json")).unwrap();
        for (scenario, fixture) in fixtures {
            // A scenario may record several traces.
            let mut by_trace: HashMap<String, Vec<Run>> = HashMap::new();
            for run in fixture["runs"].as_array().unwrap() {
                let trace_id = run["trace_id"].as_str().unwrap().to_string();
                let run: Run = serde_json::from_value(run.clone()).unwrap();
                by_trace.entry(trace_id).or_default().push(run);
            }
            let traces: Vec<ImportedTrace> = by_trace
                .into_iter()
                .map(|(trace_id, runs)| build_trace(trace_id_for(&trace_id), runs))
                .collect();
            let expected = fixture["spans"].as_array().unwrap();
            let span_count: usize = traces.iter().map(|trace| trace.spans.len()).sum();
            assert_eq!(span_count, expected.len(), "{scenario}: span count");

            for want in expected {
                let span_id = hex_id(&want["span_id"]).unwrap();
                let (trace, got) = traces
                    .iter()
                    .flat_map(|trace| trace.spans.iter().map(move |span| (trace, span)))
                    .find(|(_, span)| span.span_id == span_id)
                    .unwrap_or_else(|| panic!("{scenario}: no span {}", want["name"]));
                let context = format!("{scenario}/{}", got.name);
                assert_eq!(
                    format!("{:032x}", trace.trace_id.as_u128()),
                    want["trace_id"].as_str().unwrap(),
                    "{context}"
                );
                assert_eq!(json!(got.name), want["name"], "{context}");
                assert_eq!(
                    got.parent_span_id,
                    hex_id(&want["parent_span_id"]),
                    "{context}"
                );
                assert_eq!(
                    json!(got.start_time.timestamp_nanos_opt()),
                    want["start_time_unix_nano"],
                    "{context}"
                );
                assert_eq!(
                    json!(got.end_time.timestamp_nanos_opt()),
                    want["end_time_unix_nano"],
                    "{context}"
                );

                let want_attributes = want["attributes"].as_object().unwrap();
                let mut keys: Vec<&String> = got
                    .attributes
                    .keys()
                    .chain(want_attributes.keys())
                    .collect();
                keys.sort();
                keys.dedup();
                for key in keys {
                    let (a, b) = (
                        got.attributes.get(key).unwrap_or(&Value::Null),
                        want_attributes.get(key).unwrap_or(&Value::Null),
                    );
                    assert!(same(a, b), "{context}: {key}\n  import: {a}\n  bridge: {b}");
                }

                let want_events = want["events"].as_array().unwrap();
                assert_eq!(got.events.len(), want_events.len(), "{context}: events");
                for (event, want_event) in got.events.iter().zip(want_events) {
                    assert_eq!(json!(event.name), want_event["name"], "{context}");
                    assert_eq!(
                        Value::Object(event.attributes.clone()),
                        want_event["attributes"],
                        "{context}"
                    );
                }
            }
        }
    }

    #[test]
    fn span_ids_match_the_sdks() {
        // `fnv1a_64` in the Python and TS SDKs (`shared/ids.py`).
        assert_eq!(fnv1a_64(""), 0xCBF2_9CE4_8422_2325);
        assert_eq!(fnv1a_64("a"), 0xAF63_DC4C_8601_EC8C);
        assert_eq!(fnv1a_64("ABC"), fnv1a_64("abc"));
    }

    #[test]
    fn unfinished_runs_end_where_they_start() {
        let run = Run {
            id: "019b0c8e-0000-7000-8000-000000000001".to_string(),
            name: Some("agent".to_string()),
            run_type: Some("CHAIN".to_string()),
            start_time: Some("2026-12-01T10:00:00.5Z".to_string()),
            ..Default::default()
        };
        let trace = build_trace(Uuid::new_v4(), vec![run]);
        let span = &trace.spans[0];
        assert_eq!(span.end_time, span.start_time);
        assert_eq!(span.attributes[LANGSMITH_RUN_INCOMPLETE], json!(true));
    }

    #[test]
    fn langsmith_token_counts_fill_a_usage_without_tokens() {
        let run = Run {
            id: "019b0c8e-0000-7000-8000-000000000001".to_string(),
            run_type: Some("LLM".to_string()),
            start_time: Some("2026-12-01T10:00:00Z".to_string()),
            end_time: Some("2026-12-01T10:00:01Z".to_string()),
            outputs: json!({"usage_metadata": {"total_cost": 0.5}}),
            prompt_tokens: Some(10.0),
            completion_tokens: Some(4.0),
            total_tokens: Some(14.0),
            ..Default::default()
        };
        let attributes = &build_trace(Uuid::new_v4(), vec![run]).spans[0].attributes;
        assert_eq!(attributes["gen_ai.usage.input_tokens"], json!(10));
        assert_eq!(attributes["gen_ai.usage.output_tokens"], json!(4));
        assert_eq!(attributes["llm.usage.total_tokens"], json!(14));
        assert_eq!(attributes["gen_ai.usage.cost"], json!(0.5));
    }

    #[test]
    fn thread_id_is_the_session_when_metadata_has_none() {
        let run = Run {
            id: "019b0c8e-0000-7000-8000-000000000001".to_string(),
            run_type: Some("CHAIN".to_string()),
            start_time: Some("2026-12-01T10:00:00Z".to_string()),
            end_time: Some("2026-12-01T10:00:01Z".to_string()),
            thread_id: Some("thread-1".to_string()),
            ..Default::default()
        };
        let trace = build_trace(Uuid::new_v4(), vec![run]);
        assert_eq!(
            trace.spans[0].attributes[ASSOCIATION_SESSION_ID],
            json!("thread-1")
        );
    }
}

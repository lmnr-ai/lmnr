//! A Braintrust trace's span rows -> one imported trace, built the way the
//! Python SDK's Braintrust bridge builds spans (`bridges/braintrust/spans.py`):
//! span id = the Braintrust `span_id` (16 hex digits, else its FNV-1a), trace
//! id = the `root_span_id`, a span nested under its first `span_parents` entry.

use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::translate::{
    BRAINTRUST_METADATA, BRAINTRUST_SCORES, association_attributes, exception_attributes,
    input_attributes, is_llm, llm_attributes, metrics_attributes, output_attributes, span_type,
    tool_attributes,
};
use crate::trace_imports::{
    attributes::{SPAN_BRIDGE_NAME, SPAN_TYPE, json_text},
    ids::fnv1a_64,
    messages::truthy,
    trace::{ImportedEvent, ImportedSpan, ImportedTrace},
};

/// Where a span came from, to find it in Braintrust.
const BRAINTRUST_ROW_ID: &str = "braintrust.row.id";
const BRAINTRUST_SPAN_ID: &str = "braintrust.span.id";
const BRAINTRUST_SPAN_TYPE: &str = "braintrust.span.type";
/// A span that had not ended when it was imported; it ends where it started.
const BRAINTRUST_SPAN_INCOMPLETE: &str = "braintrust.span.incomplete";
const BRIDGE_NAME: &str = "braintrust";

/// Spans Braintrust's own backend adds to a trace (online scoring,
/// automations, topics), which the SDK never sent. Dropped with their
/// descendants.
const BACKEND_SPAN_TYPES: [&str; 4] = ["automation", "facet", "classifier", "preprocessor"];

/// A row of `project_logs` as `/btql` returns it: one span, merged.
pub type Row = Map<String, Value>;

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A Braintrust `span_id` as a 64-bit span id: itself when it is 16 hex
/// digits, else its FNV-1a (UUID ids from older SDKs). Same as the SDKs.
pub fn span_id_of(braintrust_span_id: &str) -> u64 {
    if is_hex(braintrust_span_id, 16) {
        return u64::from_str_radix(braintrust_span_id, 16)
            .unwrap_or_default()
            .max(1);
    }
    fnv1a_64(braintrust_span_id)
}

/// A Braintrust `root_span_id` as the trace id: itself when it is 32 hex
/// digits, a UUID as its 128 bits, else its FNV-1a. Same as the SDKs.
pub fn trace_id_of(root_span_id: &str) -> Uuid {
    let id = if is_hex(root_span_id, 32) {
        u128::from_str_radix(root_span_id, 16).unwrap_or_default()
    } else {
        match Uuid::parse_str(root_span_id) {
            Ok(id) => id.as_u128(),
            Err(_) => fnv1a_64(root_span_id) as u128,
        }
    };
    Uuid::from_u128(id.max(1))
}

static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);

fn object<'a>(row: &'a Row, key: &str) -> &'a Map<String, Value> {
    row.get(key).and_then(Value::as_object).unwrap_or(&EMPTY)
}

fn field<'a>(row: &'a Row, key: &str) -> &'a Value {
    row.get(key).unwrap_or(&Value::Null)
}

fn braintrust_type(row: &Row) -> Option<&str> {
    object(row, "span_attributes")
        .get("type")
        .and_then(Value::as_str)
}

fn name(row: &Row) -> String {
    object(row, "span_attributes")
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or("span")
        .to_string()
}

fn span_id(row: &Row) -> Option<&str> {
    row.get("span_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn first_parent(row: &Row) -> Option<&str> {
    row.get("span_parents")
        .and_then(Value::as_array)
        .and_then(|parents| parents.iter().find_map(Value::as_str))
}

pub fn root_span_id(row: &Row) -> Option<&str> {
    row.get("root_span_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
}

fn is_backend_span(row: &Row) -> bool {
    object(row, "span_attributes")
        .get("purpose")
        .and_then(Value::as_str)
        == Some("scorer")
        || braintrust_type(row).is_some_and(|kind| BACKEND_SPAN_TYPES.contains(&kind))
}

/// A tool span Braintrust's OpenAI wrapper logs for each `function_call`
/// item a Responses call returns. The LLM span's output already holds the
/// call, so the bridge leaves it out; provider-run tools have output, and
/// failed calls an error, so both are kept.
fn is_function_call_marker(row: &Row) -> bool {
    braintrust_type(row) == Some("tool")
        && object(row, "metadata")
            .get("tool_type")
            .and_then(Value::as_str)
            == Some("function_call")
        && field(row, "output").is_null()
        && field(row, "error").is_null()
}

fn seconds(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let seconds = value?.as_f64()?;
    Some(DateTime::from_timestamp_nanos((seconds * 1e9) as i64))
}

fn created(row: &Row) -> Option<DateTime<Utc>> {
    let created = row.get("created")?.as_str()?;
    DateTime::parse_from_rfc3339(created)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// The trace's spans, without the ones the bridge never records: rows that
/// aren't spans, Braintrust's backend spans (and their descendants), and
/// function-call markers.
pub fn build_trace(trace_id: Uuid, rows: Vec<Row>) -> ImportedTrace {
    let rows: Vec<Row> = rows
        .into_iter()
        .filter(|row| span_id(row).is_some())
        .collect();
    let children: HashMap<&str, Vec<&str>> =
        rows.iter().fold(HashMap::new(), |mut children, row| {
            if let (Some(parent), Some(id)) = (first_parent(row), span_id(row)) {
                children.entry(parent).or_default().push(id);
            }
            children
        });
    let mut dropped: HashSet<&str> = HashSet::new();
    let mut pending: Vec<&str> = rows
        .iter()
        .filter(|row| is_backend_span(row))
        .filter_map(span_id)
        .collect();
    while let Some(id) = pending.pop() {
        if dropped.insert(id) {
            pending.extend(children.get(id).into_iter().flatten());
        }
    }

    let mut spans: Vec<ImportedSpan> = rows
        .iter()
        .filter(|row| span_id(row).is_some_and(|id| !dropped.contains(id)))
        .filter(|row| !is_function_call_marker(row))
        .map(build_span)
        .collect();
    spans.sort_by_key(|span| span.start_time);
    ImportedTrace { trace_id, spans }
}

fn build_span(row: &Row) -> ImportedSpan {
    let kind = braintrust_type(row);
    let name = name(row);
    let parent = first_parent(row);
    let metadata = object(row, "metadata");
    let output = field(row, "output");

    let mut attributes = Map::new();
    attributes.insert(SPAN_TYPE.to_string(), json!(span_type(kind)));
    attributes.insert(SPAN_BRIDGE_NAME.to_string(), json!(BRIDGE_NAME));
    if let Some(id) = row.get("id").filter(|id| id.is_string()) {
        attributes.insert(BRAINTRUST_ROW_ID.to_string(), id.clone());
    }
    if let Some(id) = span_id(row) {
        attributes.insert(BRAINTRUST_SPAN_ID.to_string(), json!(id));
    }
    if let Some(kind) = kind {
        attributes.insert(BRAINTRUST_SPAN_TYPE.to_string(), json!(kind));
    }
    attributes.extend(input_attributes(kind, field(row, "input"), metadata));
    attributes.extend(output_attributes(kind, output));
    attributes.extend(tool_attributes(kind, &name, metadata));
    let mut metadata = metadata.clone();
    if is_llm(kind) {
        let (llm, rest) = llm_attributes(&metadata, output);
        attributes.extend(llm);
        metadata = rest;
    }
    let metrics = object(row, "metrics");
    attributes.extend(metrics_attributes(metrics));
    // A root span's metadata is the trace's in Braintrust; an LLM span's
    // leftovers (`stream`, response fields) stay on the span.
    let (association, rest) = association_attributes(
        &metadata,
        field(row, "tags"),
        parent.is_none() && !is_llm(kind),
    );
    attributes.extend(association);
    if !rest.is_empty() {
        attributes.insert(
            BRAINTRUST_METADATA.to_string(),
            json_text(&Value::Object(rest)),
        );
    }
    if let Some(scores) = row
        .get("scores")
        .filter(|scores| scores.as_object().is_some_and(|scores| !scores.is_empty()))
    {
        attributes.insert(BRAINTRUST_SCORES.to_string(), json_text(scores));
    }

    let start_time = seconds(metrics.get("start"))
        .or(created(row))
        .unwrap_or_default();
    let end_time = match seconds(metrics.get("end")) {
        Some(end_time) => end_time.max(start_time),
        None => {
            attributes.insert(BRAINTRUST_SPAN_INCOMPLETE.to_string(), json!(true));
            start_time
        }
    };
    let error = field(row, "error");
    let events = if truthy(error) {
        // Laminar marks a span failed by its `exception` event.
        vec![ImportedEvent {
            name: "exception".to_string(),
            time: end_time,
            attributes: exception_attributes(error),
        }]
    } else {
        Vec::new()
    };
    ImportedSpan {
        span_id: span_id(row).map(span_id_of).unwrap_or(1),
        parent_span_id: parent.map(span_id_of),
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

    fn rows(value: Value) -> Vec<Row> {
        serde_json::from_value(value).unwrap()
    }

    /// Every recorded integration, from the Python and the JS SDK, imports
    /// into the spans the live bridge builds from the same uploads.
    #[test]
    fn imports_match_the_python_bridge() {
        let fixtures: Map<String, Value> =
            serde_json::from_str(include_str!("testdata/bridge_parity.json")).unwrap();
        for (scenario, fixture) in fixtures {
            let mut by_trace: HashMap<String, Vec<Row>> = HashMap::new();
            for row in rows(fixture["rows"].clone()) {
                let root = root_span_id(&row).unwrap().to_string();
                by_trace.entry(root).or_default().push(row);
            }
            let traces: Vec<ImportedTrace> = by_trace
                .into_iter()
                .map(|(root, rows)| build_trace(trace_id_of(&root), rows))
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
                // Seconds become nanoseconds through a float on both sides,
                // and serde_json's float parsing may differ by an ulp.
                for (time, key) in [
                    (got.start_time, "start_time_unix_nano"),
                    (got.end_time, "end_time_unix_nano"),
                ] {
                    let want_nanos = want[key].as_i64().unwrap();
                    let got_nanos = time.timestamp_nanos_opt().unwrap();
                    assert!(
                        (got_nanos - want_nanos).abs() < 1_000,
                        "{context}: {key} {got_nanos} vs {want_nanos}"
                    );
                }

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
    fn ids_match_the_sdks() {
        assert_eq!(span_id_of("cd600b3048186e39"), 0xcd60_0b30_4818_6e39);
        assert_eq!(span_id_of("0000000000000000"), 1);
        assert_eq!(
            span_id_of("b2b15b8c-0531-4f25-bbaa-efa472ea9764"),
            fnv1a_64("b2b15b8c-0531-4f25-bbaa-efa472ea9764")
        );
        assert_eq!(
            trace_id_of("40dc07b9914732c686b7e4ae694f324c").to_string(),
            "40dc07b9-9147-32c6-86b7-e4ae694f324c"
        );
        assert_eq!(
            trace_id_of("B2B15B8C-0531-4F25-BBAA-EFA472EA9764").to_string(),
            "b2b15b8c-0531-4f25-bbaa-efa472ea9764"
        );
    }

    #[test]
    fn backend_spans_are_dropped_with_their_children() {
        let span = |id: &str, parent: Option<&str>, attributes: Value| {
            json!({
                "id": format!("row-{id}"),
                "span_id": id,
                "root_span_id": "40dc07b9914732c686b7e4ae694f324c",
                "span_parents": parent.map(|p| vec![p]),
                "span_attributes": attributes,
                "metrics": {"start": 1796212793.5, "end": 1796212794.0},
            })
        };
        let rows = rows(json!([
            span(
                "000000000000000a",
                None,
                json!({"name": "agent", "type": "task"})
            ),
            span(
                "000000000000000b",
                Some("000000000000000a"),
                json!({"name": "llm", "type": "llm"})
            ),
            span(
                "000000000000000c",
                Some("000000000000000a"),
                json!({"name": "Factuality", "type": "score", "purpose": "scorer"})
            ),
            span(
                "000000000000000d",
                Some("000000000000000c"),
                json!({"name": "judge", "type": "llm"})
            ),
            span(
                "000000000000000e",
                Some("000000000000000a"),
                json!({"name": "topics", "type": "facet"})
            ),
        ]));
        let trace = build_trace(Uuid::new_v4(), rows);
        let names: Vec<&str> = trace.spans.iter().map(|span| span.name.as_str()).collect();
        assert_eq!(names, vec!["agent", "llm"]);
        assert_eq!(trace.spans[1].parent_span_id, Some(10));
    }

    #[test]
    fn unfinished_spans_end_where_they_start() {
        let rows = rows(json!([{
            "id": "row-1",
            "span_id": "000000000000000a",
            "root_span_id": "40dc07b9914732c686b7e4ae694f324c",
            "span_attributes": {"name": "agent"},
            "metrics": {"start": 1796212793.5},
        }]));
        let span = &build_trace(Uuid::new_v4(), rows).spans[0];
        assert_eq!(span.end_time, span.start_time);
        assert_eq!(span.attributes[BRAINTRUST_SPAN_INCOMPLETE], json!(true));
    }
}

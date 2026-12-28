//! The shape every import converter produces: a trace whose spans carry the
//! same attributes a Laminar SDK would have sent (`lmnr.span.type`,
//! `lmnr.span.input` / `output`, `gen_ai.*`, `lmnr.association.properties.*`),
//! so ingestion parses them exactly like live traffic.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{
    opentelemetry_proto::{
        opentelemetry_proto_common_v1::{
            AnyValue, ArrayValue, KeyValue, any_value::Value as ProtoValue,
        },
        opentelemetry_proto_trace_v1::{Span as ProtoSpan, span::Event as ProtoEvent},
    },
    traces::span_attributes::{SPAN_IDS_PATH, SPAN_PATH},
};

#[derive(Debug, Clone)]
pub struct ImportedTrace {
    pub trace_id: Uuid,
    pub spans: Vec<ImportedSpan>,
}

#[derive(Debug, Clone)]
pub struct ImportedSpan {
    pub span_id: u64,
    pub parent_span_id: Option<u64>,
    pub name: String,
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub attributes: Map<String, Value>,
    pub events: Vec<ImportedEvent>,
}

#[derive(Debug, Clone)]
pub struct ImportedEvent {
    pub name: String,
    pub time: DateTime<Utc>,
    pub attributes: Map<String, Value>,
}

impl ImportedTrace {
    pub fn start_time(&self) -> Option<DateTime<Utc>> {
        self.spans.iter().map(|span| span.start_time).min()
    }

    /// The spans as OTLP, each with the `lmnr.span.path` / `lmnr.span.ids_path`
    /// a Laminar SDK would have sent, built from the tree. A span whose parent
    /// is not in the trace starts a new path.
    pub fn to_proto_spans(&self) -> Vec<ProtoSpan> {
        let by_id: HashMap<u64, &ImportedSpan> =
            self.spans.iter().map(|span| (span.span_id, span)).collect();
        self.spans
            .iter()
            .map(|span| {
                let mut proto = span.to_proto(self.trace_id);
                let mut names = Vec::new();
                let mut ids = Vec::new();
                let mut current = Some(span);
                // Bounded by the span count, so a parent cycle can't loop.
                while let Some(node) = current.filter(|_| names.len() < by_id.len()) {
                    names.push(Value::String(node.name.clone()));
                    ids.push(Value::String(
                        Uuid::from_u128(node.span_id as u128).to_string(),
                    ));
                    current = node.parent_span_id.and_then(|id| by_id.get(&id).copied());
                }
                names.reverse();
                ids.reverse();
                proto.attributes.extend(key_values(&Map::from_iter([
                    (SPAN_PATH.to_string(), Value::Array(names)),
                    (SPAN_IDS_PATH.to_string(), Value::Array(ids)),
                ])));
                proto
            })
            .collect()
    }
}

impl ImportedSpan {
    pub fn to_proto(&self, trace_id: Uuid) -> ProtoSpan {
        ProtoSpan {
            trace_id: trace_id.as_bytes().to_vec(),
            span_id: self.span_id.to_be_bytes().to_vec(),
            trace_state: String::new(),
            parent_span_id: self
                .parent_span_id
                .map(|id| id.to_be_bytes().to_vec())
                .unwrap_or_default(),
            flags: 0,
            name: self.name.clone(),
            kind: 0,
            start_time_unix_nano: unix_nanos(self.start_time),
            end_time_unix_nano: unix_nanos(self.end_time),
            attributes: key_values(&self.attributes),
            dropped_attributes_count: 0,
            events: self
                .events
                .iter()
                .map(|event| ProtoEvent {
                    time_unix_nano: unix_nanos(event.time),
                    name: event.name.clone(),
                    attributes: key_values(&event.attributes),
                    dropped_attributes_count: 0,
                })
                .collect(),
            dropped_events_count: 0,
            links: Vec::new(),
            dropped_links_count: 0,
            status: None,
        }
    }
}

fn unix_nanos(time: DateTime<Utc>) -> u64 {
    time.timestamp_nanos_opt().unwrap_or_default().max(0) as u64
}

fn key_values(attributes: &Map<String, Value>) -> Vec<KeyValue> {
    attributes
        .iter()
        .filter(|(_, value)| !value.is_null())
        .map(|(key, value)| KeyValue {
            key: key.clone(),
            value: Some(any_value(value)),
        })
        .collect()
}

/// Scalars and scalar arrays map to their OTLP types; objects and arrays
/// holding objects travel as JSON strings, which is how the SDKs send
/// `lmnr.span.input` and the `gen_ai.*.messages` attributes.
fn any_value(value: &Value) -> AnyValue {
    let value = match value {
        Value::String(s) => ProtoValue::StringValue(s.clone()),
        Value::Bool(b) => ProtoValue::BoolValue(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => ProtoValue::IntValue(i),
            None => ProtoValue::DoubleValue(n.as_f64().unwrap_or_default()),
        },
        Value::Array(items) if items.iter().all(is_scalar) => ProtoValue::ArrayValue(ArrayValue {
            values: items.iter().map(any_value).collect(),
        }),
        other => ProtoValue::StringValue(other.to_string()),
    };
    AnyValue { value: Some(value) }
}

fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    use crate::db::spans::Span;

    fn span(attributes: Value) -> ImportedSpan {
        ImportedSpan {
            span_id: 0x0102_0304_0506_0708,
            parent_span_id: Some(42),
            name: "ChatOpenAI".to_string(),
            start_time: Utc.timestamp_opt(1_765_000_000, 0).unwrap(),
            end_time: Utc.timestamp_opt(1_765_000_002, 500_000_000).unwrap(),
            attributes: attributes.as_object().unwrap().clone(),
            events: Vec::new(),
        }
    }

    #[test]
    fn ids_and_times_round_trip_through_ingestion() {
        let trace_id = Uuid::parse_str("019b0c8e-0000-7000-8000-00000000abcd").unwrap();
        let proto = span(json!({})).to_proto(trace_id);
        let parsed = Span::from_otel_span(proto, Uuid::nil());

        assert_eq!(parsed.trace_id, trace_id);
        assert_eq!(
            parsed.span_id.to_string(),
            "00000000-0000-0000-0102-030405060708"
        );
        assert_eq!(
            parsed.parent_span_id.unwrap().to_string(),
            "00000000-0000-0000-0000-00000000002a"
        );
        assert_eq!(parsed.start_time.timestamp(), 1_765_000_000);
        assert_eq!(parsed.end_time.timestamp_subsec_millis(), 500);
    }

    #[test]
    fn structured_values_travel_as_json_strings() {
        let proto = span(json!({
            "lmnr.span.type": "LLM",
            "lmnr.span.input": [{"role": "user", "content": "hi"}],
            "lmnr.association.properties.tags": ["a", "b"],
            "gen_ai.usage.input_tokens": 12,
            "gen_ai.request.temperature": 0.5,
            "dropped": null,
        }))
        .to_proto(Uuid::new_v4());
        let parsed = Span::from_otel_span(proto, Uuid::nil());
        let attributes = &parsed.attributes.raw_attributes;

        assert_eq!(
            attributes["lmnr.span.input"],
            json!(r#"[{"role":"user","content":"hi"}]"#)
        );
        assert_eq!(
            attributes["lmnr.association.properties.tags"],
            json!(["a", "b"])
        );
        assert_eq!(attributes["gen_ai.usage.input_tokens"], json!(12));
        assert_eq!(attributes["gen_ai.request.temperature"], json!(0.5));
        assert!(!attributes.contains_key("dropped"));
        assert_eq!(parsed.span_type.to_string(), "LLM");
    }

    #[test]
    fn paths_follow_the_tree() {
        let at = Utc.timestamp_opt(1_765_000_000, 0).unwrap();
        let node = |span_id: u64, parent_span_id: Option<u64>, name: &str| ImportedSpan {
            span_id,
            parent_span_id,
            name: name.to_string(),
            start_time: at,
            end_time: at,
            attributes: Map::new(),
            events: Vec::new(),
        };
        let trace = ImportedTrace {
            trace_id: Uuid::new_v4(),
            spans: vec![
                node(3, Some(2), "llm"),
                node(1, None, "agent"),
                node(2, Some(1), "step"),
                node(5, Some(4), "orphan"),
            ],
        };
        let paths: Vec<(Value, Value)> = trace
            .to_proto_spans()
            .into_iter()
            .map(|proto| {
                let attributes = Span::from_otel_span(proto, Uuid::nil())
                    .attributes
                    .raw_attributes;
                (
                    attributes[SPAN_PATH].clone(),
                    attributes[SPAN_IDS_PATH].clone(),
                )
            })
            .collect();

        assert_eq!(paths[0].0, json!(["agent", "step", "llm"]));
        assert_eq!(
            paths[0].1,
            json!([
                "00000000-0000-0000-0000-000000000001",
                "00000000-0000-0000-0000-000000000002",
                "00000000-0000-0000-0000-000000000003"
            ])
        );
        assert_eq!(paths[1].0, json!(["agent"]));
        assert_eq!(paths[3].0, json!(["orphan"]));
    }
}

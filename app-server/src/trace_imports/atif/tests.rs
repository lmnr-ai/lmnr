use std::collections::BTreeMap;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    convert::{ConvertOptions, ConvertedTrajectory, convert_trajectory},
    document, messages, reader,
    reader::Extension,
};
use crate::{
    db::spans::{Span, SpanType},
    utils::estimate_json_size,
};

fn converted(trajectory: &Value) -> ConvertedTrajectory {
    document::validate(trajectory).unwrap();
    convert_trajectory(
        trajectory,
        &ConvertOptions {
            project_id: Uuid::nil(),
            trace_id: Uuid::from_u128(7),
            received_at: Utc::now(),
        },
    )
}

fn spans(trajectory: &Value) -> Vec<Span> {
    converted(trajectory).into_spans().collect()
}

fn llm_inputs(spans: &[Span]) -> Vec<&Value> {
    spans
        .iter()
        .filter(|span| span.span_type == SpanType::LLM)
        .map(|span| span.input.as_ref().unwrap())
        .collect()
}

fn trajectory(steps: Value) -> Value {
    json!({"schema_version": "ATIF-v1.8", "agent": {"name": "bot", "version": "1"}, "steps": steps})
}

fn path(span: &Span) -> Vec<String> {
    let path = span.attributes.raw_attributes["lmnr.span.path"].as_array();
    path.unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_string())
        .collect()
}

/// The LLM calls' inputs in the order `generate.py` lists them: a trajectory's
/// own, then each embedded one's.
fn expected_inputs(
    trajectory: &Value,
    parent: Option<&Extension>,
    inputs: &mut std::slice::Iter<Value>,
    out: &mut BTreeMap<String, (Value, Value)>,
) {
    let ext = Extension::read(trajectory, parent);
    for step in reader::list(trajectory, "steps") {
        let called_model = reader::source(step) == "agent"
            && step.get("is_copied_context") != Some(&json!(true))
            && step.get("llm_call_count") != Some(&json!(0));
        if !called_model {
            continue;
        }
        let expected = inputs.next().unwrap();
        let messages = reader::list(expected, "messages")
            .iter()
            .map(|message| messages::lmnr_message(message, ext.as_ref()))
            .collect();
        // Every step of the spec's files has a span id, the plain ones have a
        // timestamp and a message.
        out.insert(
            call_key(
                reader::fields(step, ext.as_ref()).get("span_id"),
                &messages::assistant_message(step, ext.as_ref()),
            ),
            (Value::Array(messages), expected["tools"].clone()),
        );
    }
    for sub in reader::list(trajectory, "subagent_trajectories") {
        expected_inputs(sub, ext.as_ref(), inputs, out);
    }
}

fn call_key(source_span_id: Option<&Value>, output: &Value) -> String {
    format!("{source_span_id:?} {output}")
}

#[test]
fn converts_like_the_python_sdk() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("testdata/sdk_parity.json")).unwrap();
    assert!(cases.len() > 10);
    for case in &cases {
        let name = &case["name"];
        let spans = spans(&case["trajectory"]);

        let mut expected = BTreeMap::new();
        let mut inputs = reader::list(case, "inputs").iter();
        expected_inputs(&case["trajectory"], None, &mut inputs, &mut expected);
        let calls: Vec<&Span> = spans
            .iter()
            .filter(|span| span.span_type == SpanType::LLM)
            .collect();
        assert_eq!(calls.len(), reader::list(case, "inputs").len(), "{name}");
        assert_eq!(calls.len(), expected.len(), "{name}");
        for call in calls {
            let attributes = &call.attributes.raw_attributes;
            let key = call_key(
                attributes.get("lmnr.trajectory.source_span_id"),
                &call.output.as_ref().unwrap()[0],
            );
            let (messages, tools) = &expected[&key];
            assert_eq!(call.input.as_ref(), Some(messages), "{name} {key}");
            let offered = attributes.get("gen_ai.tool.definitions");
            assert_eq!(offered.unwrap_or(&json!([])), tools, "{name} {key}");
        }

        // The root stands for the plugin's own agent span.
        let mut ours: Vec<_> = spans
            .iter()
            .filter(|span| path(span).len() > 1)
            .map(|span| {
                (
                    path(span)[1..].to_vec(),
                    span.start_time.timestamp_nanos_opt().unwrap(),
                    span.end_time.timestamp_nanos_opt().unwrap(),
                    span,
                )
            })
            .collect();
        ours.sort_by_key(|(path, start, end, _)| (path.clone(), *start, *end));
        let mut theirs: Vec<_> = reader::list(case, "spans")
            .iter()
            .map(|span| {
                (
                    serde_json::from_value::<Vec<String>>(span["path"].clone()).unwrap(),
                    span["start_ns"].as_i64().unwrap(),
                    span["end_ns"].as_i64().unwrap(),
                    span,
                )
            })
            .collect();
        theirs.sort_by_key(|(path, start, end, _)| (path.clone(), *start, *end));
        assert_eq!(ours.len(), theirs.len(), "{name}");
        for ((path, start, end, span), (their_path, their_start, their_end, their)) in
            ours.iter().zip(&theirs)
        {
            assert_eq!(path, their_path, "{name}");
            // Python's timestamps pass through floats.
            assert!((start - their_start).abs() < 1_000, "{name} {path:?} start");
            assert!((end - their_end).abs() < 1_000, "{name} {path:?} end");
            let error = span
                .events
                .first()
                .map(|e| &e.attributes["exception.message"]);
            assert_eq!(
                error.unwrap_or(&Value::Null),
                &their["error"],
                "{name} {path:?}"
            );
            for (key, value) in their["attributes"].as_object().unwrap() {
                let ours = span.attributes.raw_attributes.get(key);
                let equal = ours == Some(value)
                    || ours.and_then(Value::as_f64).is_some_and(|n| Some(n) == value.as_f64())
                    // The plugin sends a structured parameter as its JSON text.
                    || ours.is_some_and(|ours| {
                        value.as_str().and_then(|text| serde_json::from_str(text).ok()).as_ref()
                            == Some(ours)
                    });
                assert!(equal, "{name} {path:?} {key}: {ours:?} != {value}");
            }
        }
    }
}

#[test]
fn the_root_span_covers_the_trajectory_and_names_it() {
    let mut document = trajectory(json!([
        {"step_id": 1, "source": "user", "message": "hi", "timestamp": "2026-01-01T00:00:00Z"},
        {"step_id": 2, "source": "agent", "message": "hello", "timestamp": "2026-01-01T00:00:03Z"},
    ]));
    document["trajectory_id"] = json!("run-1");
    document["session_id"] = json!("unknown");
    let spans = spans(&document);
    let root = &spans[0];
    assert_eq!((root.name.as_str(), root.parent_span_id), ("bot", None));
    assert_eq!(root.input, Some(json!("hi")));
    assert_eq!(root.output, Some(json!("hello")));
    assert_eq!((root.end_time - root.start_time).num_seconds(), 3);
    assert_eq!(spans[1].parent_span_id, Some(root.span_id));
    let metadata = root.attributes.metadata().unwrap();
    assert_eq!(metadata["atif_trajectory_id"], json!("run-1"));
    // A constant some producers write: it must not group unrelated runs.
    assert_eq!(root.attributes.session_id(), None);
}

#[test]
fn step_ids_may_start_at_zero() {
    let steps = |first: u64| {
        json!([
            {"step_id": first, "source": "user", "message": "hi", "timestamp": "2026-01-01T00:00:00Z"},
            {"step_id": first + 1, "source": "agent", "message": "hello", "timestamp": "2026-01-01T00:00:01Z"},
        ])
    };
    let shape = |first| {
        spans(&trajectory(steps(first)))
            .into_iter()
            .map(|span| (span.span_id, span.input, span.output, span.start_time))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(0), shape(1));
}

#[test]
fn a_replacing_compaction_restarts_the_history_after_the_system_prompt() {
    let spans = spans(&trajectory(json!([
        {"source": "system", "message": "You are an agent."},
        {"source": "user", "message": "task"},
        {"source": "agent", "message": "one"},
        {"source": "system", "message": "Compacted",
         "observation": {"results": [{"content": "summary"}]},
         "extra": {"context_management": {"type": "compaction", "boundary": "replace"}}},
        {"source": "agent", "message": "two"},
        {"source": "agent", "message": "three"},
    ])));
    let system = json!({"role": "system", "content": "You are an agent."});
    let summary = json!({"role": "user", "content": "summary"});
    assert_eq!(
        llm_inputs(&spans),
        [
            &json!([system, {"role": "user", "content": "task"}]),
            &json!([system, summary]),
            &json!([system, summary, {"role": "assistant", "content": "two"}]),
        ]
    );
}

#[test]
fn copied_and_dispatch_steps_are_not_model_calls() {
    let spans = spans(&trajectory(json!([
        {"source": "user", "message": "earlier", "is_copied_context": true},
        {"source": "agent", "message": "before", "is_copied_context": true,
         "tool_calls": [{"tool_call_id": "a", "function_name": "old", "arguments": {}}]},
        {"source": "agent", "message": "", "llm_call_count": 0,
         "tool_calls": [{"tool_call_id": "b", "function_name": "fetch", "arguments": {}}],
         "observation": {"results": [{"source_call_id": "b", "content": "page"}]}},
        {"source": "agent", "message": "now"},
    ])));
    let names: Vec<&str> = spans.iter().map(|span| span.name.as_str()).collect();
    assert_eq!(names, ["bot", "fetch", "llm"]);
    // Copied turns are still what the model read.
    assert_eq!(llm_inputs(&spans)[0][0]["content"], json!("earlier"));
}

#[test]
fn subagents_convert_once_wherever_they_are_named() {
    let sub = |id: &str, target: &str| {
        json!({"trajectory_id": id, "agent": {"name": id}, "steps": [
            {"source": "agent", "message": "x",
             "tool_calls": [{"tool_call_id": "c", "function_name": "spawn", "arguments": {}}],
             "observation": {"results": [
                {"source_call_id": "c", "subagent_trajectory_ref": [{"trajectory_id": target}]}]}},
        ]})
    };
    let mut document = trajectory(json!([
        {"source": "system", "message": "handoff",
         "observation": {"results": [{"subagent_trajectory_ref": [{"trajectory_id": "a"}]}]}},
        {"source": "agent", "message": "done"},
    ]));
    // `a` and `b` name each other; nothing names `orphan`.
    document["subagent_trajectories"] = json!([sub("a", "b"), sub("b", "a"), sub("orphan", "?")]);
    let mut paths: Vec<String> = spans(&document)
        .iter()
        .filter(|span| ["a", "b", "orphan"].contains(&span.name.as_str()))
        .map(|span| path(span).join("/"))
        .collect();
    paths.sort();
    assert_eq!(paths, ["bot/a", "bot/a/spawn/b", "bot/orphan"]);
}

#[test]
fn media_files_become_mentions_and_urls_stay_images() {
    let spans = spans(&trajectory(json!([
        {"source": "user", "message": [
            {"type": "text", "text": "look"},
            {"type": "image", "source": {"media_type": "image/png", "path": "images/a.png"}},
            {"type": "image", "source": {"media_type": "image/png", "path": "https://x.test/b.png"}},
        ]},
        {"source": "agent", "message": "ok"},
    ])));
    assert_eq!(
        llm_inputs(&spans)[0][0]["content"],
        json!([
            {"type": "text", "text": "look"},
            {"type": "text", "text": "[image: images/a.png]"},
            {"type": "image_url", "image_url": {"url": "https://x.test/b.png"}},
        ])
    );
}

#[test]
fn expanded_bytes_is_what_the_inputs_add_up_to() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("testdata/sdk_parity.json")).unwrap();
    for case in cases {
        let expected = converted(&case["trajectory"]).expanded_bytes();
        let actual: usize = llm_inputs(&spans(&case["trajectory"]))
            .iter()
            .flat_map(|input| input.as_array().unwrap())
            .map(estimate_json_size)
            .sum();
        assert_eq!(expected, actual as u64, "{}", case["name"]);
    }
}

#[test]
fn unreadable_documents_say_why() {
    let error = |document: Value| document::validate(&document).unwrap_err();
    for v2 in [
        json!({"type": "meta", "meta": {"schema_version": "ATIF-v2.0", "document_type": "trajectories"}}),
        json!({"schema_version": "ATIF-v2.0", "steps": [{"source": "user"}]}),
    ] {
        assert!(error(v2).contains("atif@1.8"));
    }
    assert!(error(json!([])).contains("JSON object"));
    assert!(error(json!({"schema_version": "OTLP", "steps": []})).contains("ATIF-v1.x"));
    assert!(error(json!({"agent": {}})).contains("steps"));
    assert!(error(trajectory(json!([]))).contains("no steps"));
    let bad_source = trajectory(json!([{"source": "user"}, {"source": "tool"}]));
    assert!(error(bad_source).contains("steps[1].source"));
}

#[test]
fn identity_is_the_trajectory_id_else_the_content() {
    let mut first = trajectory(json!([{"source": "user", "message": "a"}]));
    first["session_id"] = json!("unknown");
    let mut second = first.clone();
    second["steps"][0]["message"] = json!("b");
    assert_ne!(document::identity(&first), document::identity(&second));
    // Key order is not content.
    let reordered: Value = serde_json::from_str(
        r#"{"steps":[{"message":"a","source":"user"}],"session_id":"unknown",
            "agent":{"version":"1","name":"bot"},"schema_version":"ATIF-v1.8"}"#,
    )
    .unwrap();
    assert_eq!(document::identity(&first), document::identity(&reordered));

    first["trajectory_id"] = json!("t");
    second["trajectory_id"] = json!("t");
    assert_eq!(document::identity(&first), document::identity(&second));
    for id in ["x".repeat(10_000), "a\0b".to_string()] {
        first["trajectory_id"] = json!(id);
        assert_eq!(document::identity(&first).len(), "blake3:".len() + 64);
    }
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    assert_ne!(document::trace_id(a, "t"), document::trace_id(b, "t"));
}

#[test]
fn only_exported_files_name_a_live_trace() {
    let id = Uuid::from_u128(9);
    let mut document = trajectory(json!([{"source": "user", "message": "a"}]));
    document["extra"] = json!({"lmnr": {"spec_version": "0.1.1", "trace_ids": [id]}});
    assert!(document::exported_trace_ids(&document).is_empty());
    document["extra"]["lmnr"]["exported"] = json!(true);
    assert_eq!(document::exported_trace_ids(&document), [id]);
    document["extra"]["lmnr"]["spec_version"] = json!("0.2.0");
    assert!(document::exported_trace_ids(&document).is_empty());
}

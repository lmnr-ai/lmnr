use std::collections::HashSet;

use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    convert::{ConvertOptions, ConvertedTrajectory, convert_trajectory},
    document, reader,
    upload::{Outcome, TrajectoryResult},
};
use crate::{
    api::v1::traces::RabbitMqSpanMessage,
    db::spans::{Span, SpanType},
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

/// The spans as the producer sees them, shared inputs filled in.
fn spans(trajectory: &Value) -> Vec<Span> {
    filled(converted(trajectory).spans())
}

fn filled(messages: impl Iterator<Item = RabbitMqSpanMessage>) -> Vec<Span> {
    messages
        .map(|message| {
            let mut span = message.span;
            if let Some(input) = message.shared.input {
                span.input = Some(input.iter().map(|m| m.value().clone()).collect());
            }
            span
        })
        .collect()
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

fn v2_file(mut records: Vec<Value>) -> Value {
    let meta = json!({"schema_version": "ATIF-v2.0", "document_type": "trajectories"});
    records.insert(0, json!({"type": "meta", "meta": meta}));
    Value::Array(records)
}

fn v2_step(trajectory_id: &str, step: Value) -> Value {
    json!({"type": "step", "trajectory_id": trajectory_id, "step": step})
}

fn text(text: &str) -> Value {
    json!([{"type": "text", "text": text}])
}

fn v2_spans(file: Value) -> Vec<Span> {
    let documents = document::read(file).unwrap();
    assert_eq!(documents.len(), 1);
    spans(&documents[0].trajectory)
}

fn path(span: &Span) -> Vec<String> {
    let path = span.attributes.raw_attributes["lmnr.span.path"].as_array();
    path.unwrap()
        .iter()
        .map(|name| name.as_str().unwrap().to_string())
        .collect()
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
fn copied_steps_are_not_the_task_or_the_start_of_a_trace() {
    let mut trajectory = trajectory(json!([
        {"source": "user", "message": "earlier", "is_copied_context": true,
         "timestamp": "2026-01-01T00:00:00Z"},
        {"source": "agent", "message": "before", "is_copied_context": true,
         "timestamp": "2026-01-01T00:00:05Z"},
        {"source": "user", "message": "now", "timestamp": "2026-01-02T00:00:00Z",
         "extra": {"lmnr": {"turn_id": "a"}}},
        {"source": "agent", "message": "done", "timestamp": "2026-01-02T00:00:09Z"},
    ]));
    trajectory["trajectory_id"] = json!("t");
    trajectory["extra"] = json!({"lmnr": {"spec_version": "0.1.2"}});
    let spans = spans(&trajectory);
    let [root, llm] = &spans[..] else {
        panic!("{} spans", spans.len());
    };
    let start: chrono::DateTime<Utc> = "2026-01-02T00:00:00Z".parse().unwrap();
    assert_eq!(root.input, Some(json!("now")));
    assert_eq!((root.start_time, llm.start_time), (start, start));
    assert_eq!(llm_inputs(&spans)[0].as_array().unwrap().len(), 3);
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
fn unreadable_documents_say_why() {
    let error = |document: Value| {
        let documents = document::read(document);
        documents
            .and_then(|documents| document::validate(&documents[0].trajectory))
            .unwrap_err()
    };
    for other in [json!([]), json!("{} []"), json!("\"text\""), json!(null)] {
        let error = error(other);
        assert!(error.contains("JSON object") || error.contains("not an ATIF"));
    }
    assert!(error(json!({"schema_version": "OTLP", "steps": []})).contains("ATIF-v1.x"));
    assert!(error(json!({"agent": {}})).contains("steps"));
    assert!(error(trajectory(json!([]))).contains("no steps"));
    let bad_source = trajectory(json!([{"source": "user"}, {"source": "tool"}]));
    assert!(error(bad_source).contains("steps[1].source"));

    let root = json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {}});
    let child = |id: &str, parent: &str| {
        json!({"type": "trajectory", "trajectory_id": id,
               "trajectory": {"parent_trajectory_id": parent}})
    };
    let chain: Vec<Value> = (0..40)
        .map(|n| child(&format!("{}", n + 1), &format!("{n}")))
        .collect();
    let header = |version: &str, document_type: &str| json!({"type": "meta", "meta": {"schema_version": version, "document_type": document_type}});
    for (file, message) in [
        (header("ATIF-v2.0", "trajectories"), "NDJSON"),
        (
            json!({"schema_version": "ATIF-v2.0", "steps": []}),
            "NDJSON",
        ),
        (json!([{"type": "event", "event": {}}]), "atif convert"),
        (json!([header("ATIF-v2.0", "events")]), "atif convert"),
        (json!([header("ATIF-v3.0", "trajectories")]), "ATIF-v2.x"),
        (v2_file(vec![]), "no trajectory"),
        (v2_file(vec![root.clone()]), "no steps"),
        (v2_file(vec![root.clone(), root]), "same trajectory_id"),
        (v2_file(vec![child("a", "b"), child("b", "a")]), "ancestors"),
        (v2_file(chain), "deep"),
        (
            json!(format!(
                "{}\n{{\"type\": \"secret",
                header("ATIF-v2.0", "trajectories")
            )),
            "line 2 is not valid JSON",
        ),
    ] {
        let error = error(file);
        assert!(error.contains(message), "{error}");
        assert!(!error.contains("secret"));
    }
}

#[test]
fn identity_is_the_trajectory_id_else_the_content() {
    let identity = |document: &Value| document::read(document.clone()).unwrap().remove(0).identity;
    let mut first = trajectory(json!([{"source": "user", "message": "a"}]));
    first["session_id"] = json!("unknown");
    let mut second = first.clone();
    second["steps"][0]["message"] = json!("b");
    assert_ne!(identity(&first), identity(&second));
    // Key order is not content.
    let reordered: Value = serde_json::from_str(
        r#"{"steps":[{"message":"a","source":"user"}],"session_id":"unknown",
            "agent":{"version":"1","name":"bot"},"schema_version":"ATIF-v1.8"}"#,
    )
    .unwrap();
    assert_eq!(identity(&first), identity(&reordered));

    first["trajectory_id"] = json!("t");
    second["trajectory_id"] = json!("t");
    assert_eq!(identity(&first), identity(&second));
    for id in ["x".repeat(10_000), "a\0b".to_string()] {
        first["trajectory_id"] = json!(id);
        assert_eq!(identity(&first).len(), "blake3:".len() + 64);
    }
    let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
    assert_ne!(document::trace_id(a, "t"), document::trace_id(b, "t"));
}

#[test]
fn a_made_up_v2_id_is_no_identity() {
    // What the `atif` package writes for a v1 file with `session_id: "unknown"`.
    let file = |message: &str| {
        let carried = json!({"schema_version": "ATIF-v1.8", "omitted_trajectory_id": true});
        v2_file(vec![
            json!({"type": "trajectory", "trajectory_id": "unknown", "session_id": "unknown",
                   "trajectory": {"extensions": {"com.harborframework.v1": carried}}}),
            v2_step(
                "unknown",
                json!({"step_id": 1, "source": "user",
                                      "content": [{"type": "text", "text": message}]}),
            ),
        ])
    };
    let read = |message| document::read(file(message)).unwrap().remove(0);
    assert_eq!(read("a").identity, read("a").identity);
    assert_ne!(read("a").identity, read("b").identity);
    assert_eq!(read("a").trajectory.get("trajectory_id"), None);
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

#[test]
fn a_result_names_its_document_by_index() {
    let result = TrajectoryResult {
        index: 2,
        turn_id: None,
        trajectory_id: Some("t".to_string()),
        outcome: Outcome::AlreadyPresent {
            trace_id: Uuid::nil(),
        },
    };
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({"index": 2, "trajectoryId": "t", "status": "already_present", "traceId": Uuid::nil()})
    );
}

#[test]
fn a_v2_file_keeps_its_times_errors_and_usage() {
    let file = v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "session_id": "s", "trajectory": {
            "agent": {"name": "bot", "system_instructions": "Be brief.",
                      "model": {"name": "claude-x", "provider": "anthropic"}}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "user", "content": text("task"),
                            "start_time": "2026-01-01T00:00:00Z"}),
        ),
        v2_step(
            "t",
            json!({"step_id": 2, "source": "agent",
            "start_time": "2026-01-01T00:00:01Z", "end_time": "2026-01-01T00:00:09Z",
            "content": [{"type": "reasoning", "reasoning": {"text": "hmm"}},
                        {"type": "text", "text": "looking"}],
            "metrics": {"input_tokens": "10", "output_tokens": 5, "duration_ms": 2000},
            "actions": [{"action_id": "a", "name": "bash", "arguments": {"cmd": "ls"},
                "start_time": "2026-01-01T00:00:04Z", "end_time": "2026-01-01T00:00:09Z",
                "errored": true, "error": {"code": "ENOENT", "message": "no such file"}}]}),
        ),
        json!({"type": "from_a_later_version"}),
    ]);
    let lines: Vec<String> = file
        .as_array()
        .unwrap()
        .iter()
        .map(Value::to_string)
        .collect();
    let spans = v2_spans(file);
    let names: Vec<&str> = spans.iter().map(|span| span.name.as_str()).collect();
    assert_eq!(names, ["bot", "claude-x", "bash"]);
    let (root, llm, bash) = (&spans[0], &spans[1], &spans[2]);
    // Not written by a Laminar SDK, so its session isn't a Laminar one.
    assert_eq!(root.attributes.session_id(), None);
    assert_eq!(
        llm_inputs(&spans),
        [&json!([{"role": "system", "content": "Be brief."}, {"role": "user", "content": "task"}])]
    );
    let seconds = |span: &Span| {
        let start = "2026-01-01T00:00:00Z"
            .parse::<chrono::DateTime<Utc>>()
            .unwrap();
        (
            (span.start_time - start).num_seconds(),
            (span.end_time - start).num_seconds(),
        )
    };
    assert_eq!((seconds(llm), seconds(bash)), ((1, 3), (4, 9)));
    let attributes = &llm.attributes.raw_attributes;
    assert_eq!(attributes["gen_ai.usage.input_tokens"], json!(10));
    assert_eq!(attributes["gen_ai.request.model"], json!("claude-x"));
    assert_eq!(bash.events[0].attributes["exception.type"], json!("ENOENT"));

    // The file's text is the same document as its records.
    let from_text = v2_spans(json!(lines.join("\n")));
    assert_eq!(from_text.len(), spans.len());
    assert_eq!(from_text[1].input, spans[1].input);
}

#[test]
fn a_v2_file_can_hold_several_trajectories() {
    let root = |id: &str| json!({"type": "trajectory", "trajectory_id": id, "trajectory": {}});
    let step = |id: &str| {
        v2_step(
            id,
            json!({"step_id": 1, "source": "user", "content": text(id)}),
        )
    };
    // Records of different trajectories may interleave.
    let file = v2_file(vec![root("a"), root("b"), step("b"), step("a")]);
    let documents = document::read(file).unwrap();
    let identities: Vec<&str> = documents.iter().map(|d| d.identity.as_str()).collect();
    assert_eq!(identities, ["a", "b"]);
    assert_eq!(documents[0].trajectory["steps"][0]["message"], json!("a"));
}

#[test]
fn a_discarded_v2_branch_goes_on_from_its_parents_history() {
    let agent = |id: &str, step_id: u64, answer: &str| {
        v2_step(
            id,
            json!({"step_id": step_id, "source": "agent", "content": text(answer)}),
        )
    };
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {
            "agent": {"name": "bot", "system_instructions": "Be brief."}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "user", "content": text("task")}),
        ),
        agent("t", 2, "one"),
        agent("t", 3, "kept"),
        json!({"type": "trajectory", "trajectory_id": "t#retry-1", "trajectory": {
            "agent": {"name": "bot", "system_instructions": "Be brief."},
            "parent_trajectory_id": "t", "parent_reason": "retry", "parent_step_id": 2,
            "parent_steps_excluded": true, "first_step_id": 3}}),
        agent("t#retry-1", 3, "dropped"),
        agent("t#retry-1", 4, "dropped too"),
    ]));
    let branch = spans
        .iter()
        .find(|span| span.name == "bot (retry)")
        .unwrap();
    assert_eq!(branch.parent_span_id, Some(spans[0].span_id));
    let calls: Vec<&Span> = spans
        .iter()
        .filter(|span| span.parent_span_id == Some(branch.span_id))
        .collect();
    let inputs = llm_inputs(&spans);
    let of = |call: &Span| call.input.clone().unwrap();
    // The retry read what the kept step read, not the kept step itself.
    assert_eq!(calls.len(), 2);
    assert_eq!(&of(calls[0]), inputs[1]);
    assert_eq!(of(calls[1]).as_array().unwrap().len(), 4);
    assert_eq!(of(calls[1])[3]["content"], json!("dropped"));
}

#[test]
fn a_v2_subagent_hangs_under_the_action_that_spawned_it() {
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "agent", "content": [],
                            "actions": [{"action_id": "a", "name": "task", "output": text("done")}]}),
        ),
        json!({"type": "trajectory", "trajectory_id": "sub", "trajectory": {
            "agent": {"name": "helper"}, "parent_trajectory_id": "t",
            "parent_reason": "subagent", "parent_action_id": "a"}}),
        v2_step(
            "sub",
            json!({"step_id": 1, "source": "user", "content": text("go")}),
        ),
    ]));
    let paths: Vec<Vec<String>> = spans.iter().map(path).collect();
    assert!(paths.contains(&["bot", "task", "helper"].map(String::from).to_vec()));
    assert_eq!(spans.iter().filter(|span| span.name == "helper").count(), 1);
}

#[test]
fn a_v2_compaction_replaces_the_history() {
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "user", "content": text("task")}),
        ),
        v2_step(
            "t",
            json!({"step_id": 2, "source": "system", "content": [],
                            "compaction": {"boundary": "replace", "summary": "so far"}}),
        ),
        v2_step(
            "t",
            json!({"step_id": 3, "source": "agent", "content": text("two")}),
        ),
    ]));
    assert_eq!(
        llm_inputs(&spans),
        [&json!([{"role": "user", "content": "so far"}])]
    );
}

#[test]
fn a_compacting_v2_agent_step_keeps_its_tool_output_and_its_summary() {
    let step = |compaction: Value, content: Value| {
        v2_file(vec![
            json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {
                "name": "bot", "system_instructions": "Be brief."}}}),
            v2_step(
                "t",
                json!({"step_id": 1, "source": "user", "content": text("task")}),
            ),
            v2_step(
                "t",
                json!({"step_id": 2, "source": "agent", "content": content,
                "compaction": compaction,
                "actions": [{"action_id": "a", "name": "bash", "output": text("tool output")}]}),
            ),
            v2_step(
                "t",
                json!({"step_id": 3, "source": "agent", "content": text("next")}),
            ),
        ])
    };
    for file in [
        step(
            json!({"boundary": "replace", "summary": "so far"}),
            text("compacting"),
        ),
        // The summary is only the model's answer.
        step(json!({"boundary": "replace"}), text("so far")),
    ] {
        let spans = v2_spans(file);
        let names: Vec<&str> = spans.iter().map(|span| span.name.as_str()).collect();
        assert_eq!(names, ["bot", "llm", "bash", "llm"]);
        assert_eq!(spans[2].output, Some(json!("tool output")));
        assert_eq!(
            llm_inputs(&spans)[1],
            &json!([{"role": "system", "content": "Be brief."}, {"role": "user", "content": "so far"}])
        );
    }
}

#[test]
fn a_leading_compaction_is_history_and_not_the_system_prompt() {
    for instructions in [json!(null), json!("Be brief.")] {
        let spans = v2_spans(v2_file(vec![
            json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {
                "agent": {"name": "bot", "system_instructions": instructions}}}),
            // Has content of its own, and a hook's output next to the summary.
            v2_step(
                "t",
                json!({"step_id": 1, "source": "system", "content": text("Compacted"),
                "compaction": {"boundary": "replace", "summary": "so far"},
                "actions": [{"action_id": "h", "type": "system", "output": text("hook")}]}),
            ),
            v2_step(
                "t",
                json!({"step_id": 2, "source": "agent", "content": text("next")}),
            ),
        ]));
        let mut expected = vec![
            json!({"role": "user", "content": "so far"}),
            json!({"role": "user", "content": "hook"}),
        ];
        if let Some(text) = instructions.as_str() {
            expected.insert(0, json!({"role": "system", "content": text}));
        }
        assert_eq!(llm_inputs(&spans), [&json!(expected)]);
    }
}

#[test]
fn a_v2_turn_keeps_the_order_the_model_gave_it() {
    let reasoning = |text: &str| json!({"type": "reasoning", "reasoning": {"text": text}});
    let part = |text: &str| json!({"type": "text", "text": text});
    let call = |id: &str| json!({"type": "action", "action_id": id});
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "agent",
            "content": [reasoning("one"), call("a"), reasoning("two"), part("text"), call("b")],
            // The content doesn't mention every action.
            "actions": [{"action_id": "a", "name": "x"}, {"action_id": "b", "name": "y"},
                        {"action_id": "c", "name": "z"}]}),
        ),
        v2_step(
            "t",
            json!({"step_id": 2, "source": "agent", "content": text("next")}),
        ),
    ]));
    let call = |id: &str, name: &str| json!({"type": "tool_call", "id": id, "name": name, "arguments": {}});
    let turn = json!({"role": "assistant", "content": [
        {"type": "reasoning", "text": "one"}, call("a", "x"), {"type": "reasoning", "text": "two"},
        part("text"), call("b", "y"), call("c", "z")]});
    assert_eq!(spans[1].output, Some(json!([turn])));
    // Later calls read the same turn.
    assert_eq!(llm_inputs(&spans)[1][0], turn);
}

#[test]
fn a_model_call_inside_a_v2_tool_has_its_own_span() {
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {
            "agent": {"name": "bot", "model": {"name": "big", "provider": "openai"}}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "agent", "content": [],
            "actions": [{"action_id": "a", "name": "summarize", "output": text("short"),
                "start_time": "2026-01-01T00:00:01Z", "end_time": "2026-01-01T00:00:03Z",
                "model": {"name": "small", "provider": "gemini"},
                "metrics": {"input_tokens": 200, "output_tokens": 50, "cost_usd": 0.001}}]}),
        ),
    ]));
    let names: Vec<&str> = spans.iter().map(|span| span.name.as_str()).collect();
    assert_eq!(names, ["bot", "big", "summarize", "small"]);
    let (tool, inner) = (&spans[2], &spans[3]);
    assert_eq!(inner.span_type, SpanType::LLM);
    assert_eq!(inner.parent_span_id, Some(tool.span_id));
    assert_eq!(
        (inner.start_time, inner.end_time),
        (tool.start_time, tool.end_time)
    );
    let attributes = &inner.attributes.raw_attributes;
    assert_eq!(attributes["gen_ai.system"], json!("gemini"));
    assert_eq!(attributes["gen_ai.usage.input_tokens"], json!(200));
    assert_eq!(attributes["gen_ai.usage.output_tokens"], json!(50));
    assert_eq!(attributes["gen_ai.usage.cost"], json!(0.001));
}

#[test]
fn a_v2_compaction_summary_comes_before_the_calls_of_its_step() {
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "agent",
            "content": [{"type": "reasoning", "reasoning": {"text": "hmm"}},
                        {"type": "action", "action_id": "a"}],
            "compaction": {"boundary": "replace", "summary": "so far"},
            "actions": [{"action_id": "a", "name": "x"}]}),
        ),
    ]));
    let turn = json!({"role": "assistant", "content": [
        {"type": "reasoning", "text": "hmm"}, {"type": "text", "text": "so far"},
        {"type": "tool_call", "id": "a", "name": "x", "arguments": {}}]});
    assert_eq!(spans[1].output, Some(json!([turn])));
}

#[test]
fn a_model_call_inside_an_untimed_v2_tool_ends_with_the_tool() {
    let child = |id: &str, parent: &str, action: &str| {
        json!({"type": "trajectory", "trajectory_id": id, "trajectory": {
            "agent": {"name": id}, "parent_trajectory_id": parent,
            "parent_reason": "subagent", "parent_action_id": action}})
    };
    let spans = v2_spans(v2_file(vec![
        json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
        v2_step(
            "t",
            json!({"step_id": 1, "source": "agent", "content": [],
            "start_time": "2026-01-01T00:00:01Z",
            "actions": [{"action_id": "a", "name": "task", "model": {"name": "small"},
                         "metrics": {"input_tokens": 1}}]}),
        ),
        child("sub", "t", "a"),
        v2_step(
            "sub",
            json!({"step_id": 1, "source": "agent", "content": [],
            "start_time": "2026-01-01T00:00:02Z", "end_time": "2026-01-01T00:00:03Z",
            "actions": [{"action_id": "b", "name": "inner"}]}),
        ),
        // Runs past everything its parent recorded.
        child("deep", "sub", "b"),
        v2_step(
            "deep",
            json!({"step_id": 1, "source": "agent", "content": text("done"),
            "start_time": "2026-01-01T00:00:04Z", "end_time": "2026-01-01T00:00:09Z"}),
        ),
    ]));
    let named = |name: &str| spans.iter().find(|span| span.name == name).unwrap();
    let (tool, call, deep) = (named("task"), named("small"), named("deep"));
    assert_eq!(call.parent_span_id, Some(tool.span_id));
    assert_eq!(
        (call.start_time, call.end_time),
        (tool.start_time, tool.end_time)
    );
    assert_eq!(tool.end_time, deep.end_time);
}

#[test]
fn only_a_v2_compaction_with_a_summary_to_inject_adds_to_later_inputs() {
    // What the call after a step with this compaction reads.
    let next_input = |source: &str, content: Value, compaction: Value| {
        let spans = v2_spans(v2_file(vec![
            json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
            v2_step(
                "t",
                json!({"step_id": 1, "source": "user", "content": text("task")}),
            ),
            v2_step(
                "t",
                json!({"step_id": 2, "source": source, "content": content,
                                "compaction": compaction}),
            ),
            v2_step(
                "t",
                json!({"step_id": 3, "source": "agent", "content": text("next")}),
            ),
        ]));
        let inputs = llm_inputs(&spans);
        inputs[inputs.len() - 1].as_array().unwrap()[1..].to_vec()
    };
    let message = |role: &str, content: &str| json!({"role": role, "content": content});
    let answer = message("assistant", "answer");
    let own = message("system", "own text");
    let injected = message("system", "summary");

    for compaction in [
        json!({"boundary": "truncate"}),
        json!({"boundary": "truncate", "summary": "summary"}),
        json!({"boundary": "append"}),
        json!({"trigger": "pruning"}),
    ] {
        let agent = next_input("agent", text("answer"), compaction.clone());
        assert_eq!(agent, [answer.clone()], "{compaction}");
        let system = next_input("system", text("own text"), compaction.clone());
        assert_eq!(system, [own.clone()], "{compaction}");
        let bare = next_input("system", json!([]), compaction.clone());
        assert!(bare.is_empty(), "{compaction}");
    }

    let append = json!({"boundary": "append", "summary": "summary"});
    assert_eq!(
        next_input("agent", text("answer"), append.clone()),
        [answer, injected.clone()]
    );
    assert_eq!(
        next_input("system", text("own text"), append.clone()),
        [own, message("user", "summary")]
    );
    for content in [json!([]), text("summary")] {
        assert_eq!(
            next_input("system", content, append.clone()),
            [injected.clone()]
        );
    }
}

#[test]
fn a_v2_summarizer_runs_at_its_step_even_when_no_summary_enters_the_context() {
    let step = |id: u32, source: &str, content: Value, compaction: Value| {
        v2_step(
            "t",
            json!({"step_id": id, "source": source, "content": content,
                   "start_time": format!("2026-01-01T00:0{id}:00Z"), "compaction": compaction}),
        )
    };
    for (boundary, content) in [
        (json!("truncate"), text("answer")),
        (json!("append"), text("answer")),
        (json!(null), text("answer")),
        (json!("replace"), json!([])),
    ] {
        let spans = v2_spans(v2_file(vec![
            json!({"type": "trajectory", "trajectory_id": "t", "trajectory": {"agent": {"name": "bot"}}}),
            step(1, "user", text("task"), json!(null)),
            step(
                2,
                "agent",
                content,
                json!({"boundary": boundary, "compaction_trajectory_id": "sub"}),
            ),
            step(3, "agent", text("next"), json!(null)),
            step(4, "agent", text("last"), json!(null)),
            // No times of its own, so it takes those of the step that names it.
            json!({"type": "trajectory", "trajectory_id": "sub", "trajectory": {
                "agent": {"name": "summarizer"}, "parent_trajectory_id": "t",
                "parent_reason": "compaction"}}),
            v2_step(
                "sub",
                json!({"step_id": 1, "source": "user", "content": text("summarize")}),
            ),
        ]));
        let summarizer: Vec<_> = spans
            .iter()
            .filter(|s| s.name == "summarizer (compaction)")
            .collect();
        assert_eq!(summarizer.len(), 1, "{boundary}");
        let start = summarizer[0].start_time.to_rfc3339();
        assert!(
            start.starts_with("2026-01-01T00:02:00"),
            "{boundary}: {start}"
        );

        let inputs = llm_inputs(&spans);
        let last = inputs[inputs.len() - 1].as_array().unwrap();
        let roles: Vec<_> = last.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["user", "assistant", "assistant"], "{boundary}");
    }
}

/// Two turns, a system prompt before them and a subagent in the second.
fn two_turns() -> Value {
    let mut document = trajectory(json!([
        {"source": "system", "message": "You are an agent."},
        {"source": "user", "message": "one", "timestamp": "2026-01-01T00:00:00Z",
         "extra": {"lmnr": {"turn_id": "t1"}}},
        {"source": "agent", "message": "first", "timestamp": "2026-01-01T00:00:03Z"},
        {"source": "user", "message": "two", "timestamp": "2026-01-01T09:00:00Z",
         "extra": {"lmnr": {"turn_id": "t2"}}},
        {"source": "agent", "message": "", "timestamp": "2026-01-01T09:00:02Z",
         "tool_calls": [{"tool_call_id": "c", "function_name": "Agent", "arguments": {}}],
         "observation": {"results": [{"source_call_id": "c", "content": "found",
             "subagent_trajectory_ref": [{"trajectory_id": "sub"}]}]}},
        {"source": "agent", "message": "second", "timestamp": "2026-01-01T09:00:05Z"},
    ]));
    document["trajectory_id"] = json!("session");
    document["session_id"] = json!("session");
    document["final_metrics"] = json!({"total_steps": 6});
    document["extra"] = json!({"lmnr": {"spec_version": reader::SPEC_VERSION_TEXT}});
    document["subagent_trajectories"] = json!([{
        "trajectory_id": "sub", "agent": {"name": "helper", "version": "1"},
        "steps": [{"source": "user", "message": "look"}, {"source": "agent", "message": "found"}],
    }]);
    document
}

#[test]
fn each_turn_is_a_trace_that_still_reads_the_turns_before_it() {
    let converted = converted(&two_turns());
    let turn_ids: Vec<_> = converted.traces.iter().map(|t| t.turn_id.clone()).collect();
    assert_eq!(turn_ids, [Some("t1".to_string()), Some("t2".to_string())]);

    let turns: Vec<Vec<Span>> = converted
        .traces
        .iter()
        .map(|trace| filled(converted.spans_of(&[trace])))
        .collect();
    for (trace, spans) in converted.traces.iter().zip(&turns) {
        assert_eq!(trace.span_count, spans.len());
        let ids: HashSet<Uuid> = spans.iter().map(|span| span.span_id).collect();
        for (index, span) in spans.iter().enumerate() {
            assert_eq!(span.trace_id, trace.trace_id);
            assert_eq!(span.attributes.session_id().as_deref(), Some("session"));
            // Parents are in the same trace, and only the first span has none.
            assert_eq!(span.parent_span_id.is_none(), index == 0);
            assert!(
                span.parent_span_id
                    .is_none_or(|parent| ids.contains(&parent))
            );
        }
    }
    assert_ne!(turns[0][0].trace_id, turns[1][0].trace_id);

    let root = &turns[1][0];
    assert_eq!(root.input, Some(json!("two")));
    assert_eq!(root.output, Some(json!("second")));
    // Not from the start of the conversation, nine hours earlier.
    assert_eq!((root.end_time - root.start_time).num_seconds(), 5);
    assert_eq!(
        root.attributes.metadata().unwrap()["atif_turn_id"],
        json!("t2")
    );
    assert!(
        !root
            .attributes
            .raw_attributes
            .contains_key("atif.final_metrics")
    );
    assert_eq!(turns[0][0].output, Some(json!("first")));

    let names: Vec<&str> = turns[1].iter().map(|span| span.name.as_str()).collect();
    assert_eq!(names, ["bot", "llm", "Agent", "helper", "llm", "llm"]);
    let call = llm_inputs(&turns[1])[0];
    let texts: Vec<_> = call
        .as_array()
        .unwrap()
        .iter()
        .map(|m| &m["content"])
        .collect();
    assert_eq!(texts, ["You are an agent.", "one", "first", "two"]);
}

#[test]
fn a_conversation_that_grew_keeps_the_traces_of_its_turns() {
    let grown = two_turns();
    let mut first = grown.clone();
    first["steps"].as_array_mut().unwrap().truncate(3);
    let traces = |document: &Value| {
        let converted = converted(document);
        let traces = converted.traces.iter();
        traces
            .map(|trace| {
                let spans = filled(converted.spans_of(&[trace]));
                (trace.trace_id, spans.iter().map(|s| s.span_id).collect())
            })
            .collect::<Vec<(Uuid, Vec<Uuid>)>>()
    };
    // The subagent no step names goes with the last turn, so leave it out.
    first["subagent_trajectories"] = json!([]);
    assert_eq!(traces(&first)[0], traces(&grown)[0]);
}

#[test]
fn turns_need_ids_that_tell_them_apart() {
    let mut repeated = two_turns();
    repeated["steps"][3]["extra"]["lmnr"]["turn_id"] = json!("t1");
    let error = document::validate(&repeated).unwrap_err();
    assert_eq!(
        error,
        "steps[3].extra.lmnr.turn_id is already another turn's"
    );

    let mut unnamed = two_turns();
    unnamed.as_object_mut().unwrap().remove("trajectory_id");
    let error = document::validate(&unnamed).unwrap_err();
    assert_eq!(error, "a trajectory with turns needs a trajectory_id");

    // Without a readable lmnr-atif version the marks mean nothing.
    unnamed["extra"] = json!({});
    assert_eq!(converted(&unnamed).traces.len(), 1);

    let long = "x".repeat(300);
    assert_eq!(document::turn_identity("session", "t1"), "session#t1");
    assert!(document::turn_identity("session", &long).starts_with("blake3:"));
}

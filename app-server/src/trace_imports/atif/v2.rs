//! Reads ATIF v2 files (NDJSON, `trajectory.atif.jsonl`) into the v1 shape the
//! converter takes. The only module that knows v2; the shape it produces is
//! never stored or returned. Spec: `spec/v2.0/SPEC.md` in harbor-framework/atif.
//!
//! What v1 has no core field for (call and tool times, errors, provider) goes
//! in the lmnr-atif fields made for it, marked [`CORE_ONLY`]. A file converted
//! from v1 by the `atif` package carries the v1 fields it had no place for in
//! [`V1_NAMESPACE`]: those are put back, and nothing is derived.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::{Map, Value, json};

use super::reader::{
    self, CORE_ONLY, INHERITS_BEFORE_STEP, LLM_CALL, ORDERED_CONTENT, SPEC_VERSION_TEXT,
};
use crate::traces::dedup::content_hash;

/// Where the `atif` package keeps v1 fields that v2 has no place for.
const V1_NAMESPACE: &str = "com.harborframework.v1";
/// How deep trajectories may nest. A flat file could otherwise chain thousands.
pub const MAX_DEPTH: usize = 16;
/// Longer than any model call; keeps the time arithmetic in range.
const MAX_DURATION_MS: f64 = 1e10;

type Object = Map<String, Value>;

/// One root trajectory of a file, its children embedded.
pub struct Root {
    pub trajectory: Value,
    /// Hash of its content, when the converter made up its `trajectory_id`.
    pub content_id: Option<String>,
}

/// Whether `record` can be the first line of a v2 file: its header, or an event
/// of a stream that has none.
pub fn is_first_record(record: &Value) -> bool {
    matches!(reader::text(record, "type"), Some("meta" | "event")) && record.get("steps").is_none()
}

pub fn parse_lines(text: &str) -> Result<Vec<Value>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line).map_err(|_| format!("line {} is not valid JSON", index + 1))
        })
        .collect()
}

/// The root trajectories of a file, in its order. Errors never quote content.
pub fn read(records: Vec<Value>) -> Result<Vec<Root>, String> {
    let version = check_header(records.first().unwrap_or(&Value::Null))?;
    let mut nodes = group(records)?;
    let order = link(&mut nodes)?;
    let mut content_ids: HashMap<usize, String> = order
        .iter()
        .filter(|&&index| nodes[index].parent.is_none() && nodes[index].is_id_made_up)
        .map(|&index| (index, content_id(&nodes, index)))
        .collect();

    let ids: HashSet<String> = nodes.iter().map(|node| node.id.clone()).collect();

    // Children first, so that a parent can embed them.
    let mut mapped: Vec<Option<Value>> = nodes.iter().map(|_| None).collect();
    for &index in order.iter().rev() {
        let trajectory = object(std::mem::take(&mut nodes[index].trajectory));
        let steps = std::mem::take(&mut nodes[index].steps);
        let node = &nodes[index];
        let mut spawned: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut embedded = Vec::new();
        for &child in &node.children {
            embedded.extend(mapped[child].take());
            let child = &nodes[child];
            if let Some(action) = &child.parent_action_id {
                spawned.entry(action).or_default().push(&child.id);
            }
        }
        mapped[index] = Some(map_trajectory(
            node, trajectory, steps, embedded, &spawned, &ids, &version,
        ));
    }
    Ok(mapped
        .into_iter()
        .enumerate()
        .filter_map(|(index, trajectory)| {
            Some(Root {
                trajectory: trajectory?,
                content_id: content_ids.remove(&index),
            })
        })
        .collect())
}

fn check_header(first: &Value) -> Result<String, String> {
    const EVENTS: &str = "this is an ATIF event stream; convert it to a trajectories file with \
                          `atif convert <file> --to atif@2.0`";
    if reader::text(first, "type") == Some("event") {
        return Err(EVENTS.to_string());
    }
    let meta = first.get("meta").unwrap_or(&Value::Null);
    let version = reader::text(meta, "schema_version")
        .filter(|version| version.starts_with("ATIF-v2."))
        .ok_or("meta.schema_version must be ATIF-v2.x")?;
    match reader::text(meta, "document_type") {
        Some("trajectories") => Ok(version.to_string()),
        Some("events") => Err(EVENTS.to_string()),
        _ => Err("meta.document_type must be trajectories".to_string()),
    }
}

/// A `trajectory` record with its `step` records.
struct Node {
    id: String,
    session_id: Option<String>,
    trajectory: Value,
    steps: Vec<Value>,
    parent: Option<usize>,
    children: Vec<usize>,
    parent_action_id: Option<String>,
    /// Converted from a v1 file.
    from_v1: bool,
    /// The v1 file had no `trajectory_id` / `session_id`.
    is_id_made_up: bool,
    is_session_made_up: bool,
}

/// Steps may come before, or interleaved with, other trajectories' records.
/// Records of an unknown type are skipped, as the spec asks.
fn group(records: Vec<Value>) -> Result<Vec<Node>, String> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    let mut steps = Vec::new();
    for record in records {
        let kind = reader::text(&record, "type").unwrap_or_default();
        if !matches!(kind, "trajectory" | "step") {
            continue;
        }
        let id = reader::text(&record, "trajectory_id")
            .ok_or_else(|| format!("a {kind} record has no trajectory_id"))?
            .to_string();
        if kind == "step" {
            steps.push((id, record));
            continue;
        }
        if by_id.insert(id.clone(), nodes.len()).is_some() {
            return Err("two trajectories have the same trajectory_id".to_string());
        }
        let session_id = reader::text(&record, "session_id").map(str::to_string);
        let trajectory = object(record).remove("trajectory").unwrap_or_default();
        let carried = trajectory
            .get("extensions")
            .and_then(|extensions| extensions.get(V1_NAMESPACE))
            .unwrap_or(&Value::Null);
        let is_made_up = |key: &str| carried.get(key) == Some(&Value::Bool(true));
        nodes.push(Node {
            id,
            session_id,
            from_v1: reader::text(carried, "schema_version").is_some(),
            is_id_made_up: is_made_up("omitted_trajectory_id"),
            is_session_made_up: is_made_up("omitted_session_id"),
            parent_action_id: reader::text(&trajectory, "parent_action_id").map(str::to_string),
            trajectory,
            steps: Vec::new(),
            parent: None,
            children: Vec::new(),
        });
    }
    if nodes.is_empty() {
        return Err("the file has no trajectory records".to_string());
    }
    for (id, record) in steps {
        let index = *by_id
            .get(&id)
            .ok_or("a step's trajectory_id names no trajectory of the file")?;
        let step = object(record).remove("step").unwrap_or_default();
        nodes[index].steps.push(step);
    }
    for index in 0..nodes.len() {
        // A parent in another file leaves its child a root.
        let parent = reader::text(&nodes[index].trajectory, "parent_trajectory_id")
            .and_then(|id| by_id.get(id))
            .copied();
        nodes[index].parent = parent;
        if let Some(parent) = parent {
            nodes[parent].children.push(index);
        }
    }
    Ok(nodes)
}

/// The nodes, parents before children.
fn link(nodes: &mut [Node]) -> Result<Vec<usize>, String> {
    let mut level: Vec<usize> = (0..nodes.len())
        .filter(|&index| nodes[index].parent.is_none())
        .collect();
    let mut order = Vec::with_capacity(nodes.len());
    let mut depth = 0;
    while !level.is_empty() {
        if depth > MAX_DEPTH {
            return Err(format!("trajectories nest more than {MAX_DEPTH} deep"));
        }
        order.extend_from_slice(&level);
        level = level
            .iter()
            .flat_map(|&index| nodes[index].children.iter().copied())
            .collect();
        depth += 1;
    }
    if order.len() < nodes.len() {
        return Err("some trajectories are their own ancestors".to_string());
    }
    Ok(order)
}

/// Of the records themselves and not of what they map to, so that a change to
/// the mapping doesn't make a stored trajectory look new.
fn content_id(nodes: &[Node], root: usize) -> String {
    let mut hashes = Vec::new();
    let mut pending = vec![root];
    while let Some(index) = pending.pop() {
        let node = &nodes[index];
        hashes.push(hex::encode(content_hash(&node.trajectory)));
        hashes.extend(node.steps.iter().map(|s| hex::encode(content_hash(s))));
        pending.extend(&node.children);
    }
    format!("blake3:{}", hex::encode(content_hash(&json!(hashes))))
}

fn map_trajectory(
    node: &Node,
    mut trajectory: Object,
    steps: Vec<Value>,
    embedded: Vec<Value>,
    spawned: &HashMap<&str, Vec<&str>>,
    ids: &HashSet<String>,
    version: &str,
) -> Value {
    let mut extensions = take_object(&mut trajectory, "extensions");
    let mut carried = take_object(&mut extensions, V1_NAMESPACE);
    let mut agent = take_object(&mut trajectory, "agent");
    let model = take_object(&mut agent, "model");
    let instructions = take_text(&mut agent, "system_instructions");
    let reason = take_text(&mut trajectory, "parent_reason");
    let is_delta = trajectory.get("parent_steps_excluded") == Some(&Value::Bool(true));
    let first_step = steps.first().and_then(|step| whole(step.get("step_id")));

    let context = StepContext {
        from_v1: node.from_v1,
        is_candidate: reason.as_deref() == Some("candidate"),
        model: &model,
        spawned,
        ids,
    };
    let mut mapped: Vec<Value> = steps
        .into_iter()
        .flat_map(|step| map_step(object(step), &context))
        .collect();
    // A delta branch has its parent's prompt. A converted file's prompt is in
    // its steps already; the converter only copies one here.
    if let Some(text) = instructions.filter(|_| !is_delta && !node.from_v1) {
        let leading = reader::leading_system_count(&mapped);
        let is_step = |step: &Value| step.get("message").and_then(Value::as_str) == Some(&text);
        if !mapped[..leading].iter().any(is_step) {
            mapped.insert(0, json!({"source": "system", "message": text}));
        }
    }

    let mut out = Object::new();
    out.insert("schema_version".to_string(), json!(version));
    if !node.is_id_made_up || node.parent.is_some() {
        out.insert("trajectory_id".to_string(), json!(node.id));
    }
    if !node.is_session_made_up {
        put(&mut out, "session_id", node.session_id.clone());
    }
    out.insert("steps".to_string(), Value::Array(mapped));
    out.insert("subagent_trajectories".to_string(), Value::Array(embedded));
    put(&mut out, "notes", trajectory.remove("notes"));
    let totals = take_object(&mut trajectory, "final_metrics");
    if !totals.is_empty() {
        out.insert("final_metrics".to_string(), map_final_metrics(totals));
    }
    put(
        &mut out,
        "continued_trajectory_ref",
        carried.remove("continued_trajectory_ref"),
    );
    if is_delta && node.parent.is_some() {
        let before = first_step.or_else(|| {
            whole(trajectory.get("parent_step_id")).map(|step_id| step_id.saturating_add(1))
        });
        put(&mut out, INHERITS_BEFORE_STEP, before);
    }

    let mut extra = take_object(&mut carried, "extra");
    if !node.from_v1 {
        extra.insert(
            "lmnr".to_string(),
            json!({"spec_version": SPEC_VERSION_TEXT, CORE_ONLY: true}),
        );
        for key in [
            "title",
            "version",
            "status",
            "error",
            "tags",
            "environments",
            "parent_trajectory_id",
            "parent_step_id",
        ] {
            put(&mut extra, key, trajectory.remove(key));
        }
        put(&mut extra, "parent_reason", reason.clone());
        if !extensions.is_empty() {
            extra.insert("extensions".to_string(), Value::Object(extensions));
        }
    }
    out.insert("extra".to_string(), Value::Object(extra));
    // Tells a discarded branch from the run it left.
    let branch = reason.filter(|reason| node.parent.is_some() && reason != "subagent");
    out.insert(
        "agent".to_string(),
        map_agent(agent, model, branch, node.from_v1),
    );
    Value::Object(out)
}

fn map_agent(mut agent: Object, mut model: Object, branch: Option<String>, from_v1: bool) -> Value {
    let mut out = Object::new();
    let name = take_text(&mut agent, "name").unwrap_or_else(|| "agent".to_string());
    let name = match branch {
        Some(reason) => format!("{name} ({reason})"),
        None => name,
    };
    out.insert("name".to_string(), json!(name));
    put(&mut out, "version", agent.remove("version"));
    put(&mut out, "model_name", model.remove("name"));
    let tools: Vec<Value> = take_list(&mut agent, "tools")
        .into_iter()
        .map(|tool| map_tool(object(tool)))
        .collect();
    if !tools.is_empty() {
        out.insert("tool_definitions".to_string(), Value::Array(tools));
    }

    let mut extensions = take_object(&mut agent, "extensions");
    let mut extra = take_object(&mut take_object(&mut extensions, V1_NAMESPACE), "extra");
    if !from_v1 {
        put(&mut extra, "role", agent.remove("role"));
        if !model.is_empty() {
            extra.insert("model".to_string(), Value::Object(model));
        }
    }
    if !extra.is_empty() {
        out.insert("extra".to_string(), Value::Object(extra));
    }
    Value::Object(out)
}

fn map_tool(mut tool: Object) -> Value {
    let mut extensions = take_object(&mut tool, "extensions");
    let raw = take_object(&mut extensions, V1_NAMESPACE).remove("raw_tool_definition");
    if let Some(raw) = raw {
        return raw;
    }
    let mut function = Object::new();
    put(&mut function, "name", tool.remove("name"));
    put(&mut function, "description", tool.remove("description"));
    put(&mut function, "parameters", tool.remove("input_schema"));
    json!({"type": "function", "function": function})
}

struct StepContext<'a> {
    from_v1: bool,
    /// The trajectory is one of several tried from the same point.
    is_candidate: bool,
    /// The trajectory's model; a step only names its own when it differs.
    model: &'a Object,
    /// Child trajectories by the action that spawned them.
    spawned: &'a HashMap<&'a str, Vec<&'a str>>,
    /// Every trajectory of the file.
    ids: &'a HashSet<String>,
}

impl StepContext<'_> {
    /// Whether another trajectory made the step's calls. A winning candidate's
    /// steps are merged into the run: with the candidate not in the file, they
    /// are the only record of them.
    fn is_copied(&self, step: &Object) -> bool {
        let Some(original) = step
            .get("original_trajectory_id")
            .filter(|id| !id.is_null())
        else {
            return false;
        };
        let is_merged = !self.is_candidate
            && step.get("original_trajectory_reason") == Some(&json!("candidate"));
        !is_merged || original.as_str().is_some_and(|id| self.ids.contains(id))
    }
}

/// The step, and up to two more. One for the actions its actions ran: the model
/// never issued those, so they can't be among its tool calls. One for the
/// compaction of a step that isn't a `system` one, the only kind that can carry
/// it in v1.
fn map_step(mut step: Object, context: &StepContext) -> Vec<Value> {
    let mut carried = take_carried(&mut step);
    let mut extra = take_object(&mut carried, "extra");
    let source = take_text(&mut step, "source").unwrap_or_default();
    let is_agent = source == "agent";
    let step_id = step.remove("step_id").map(number);
    let (mut start, mut end) = (step.remove("start_time"), step.remove("end_time"));
    let mut metrics = take_object(&mut step, "metrics");
    let actions = take_list(&mut step, "actions");
    let mut lmnr = Object::new();

    let mut content = Content::default();
    for part in take_list(&mut step, "content") {
        content.add(object(part));
    }

    if is_agent && !context.from_v1 {
        // A step ends with its last tool, the call after `duration_ms`. Without
        // one, a step with tools only says when the model's output began.
        if let Some(call_end) = call_end(start.as_ref(), metrics.get("duration_ms")) {
            put(&mut lmnr, "start_time", start.take());
            lmnr.insert("end_time".to_string(), json!(call_end));
            end = Some(json!(call_end));
        } else if !actions.is_empty() {
            end = start.take().or(end);
        }
        let model = take_object(&mut step, "model");
        map_model(model, context.model, &mut step, &mut lmnr);
        put(&mut lmnr, "response_id", metrics.remove("response_id"));
        let stop_reason = take_text(&mut step, "stop_reason");
        let failed = matches!(stop_reason.as_deref(), Some("errored" | "timed_out"));
        set_failure(
            &mut lmnr,
            step.remove("error"),
            failed.then_some(true),
            stop_reason.as_deref().unwrap_or("Error"),
        );
        put(&mut lmnr, "finish_reason", stop_reason);
    } else {
        let mut model = take_object(&mut step, "model");
        put(&mut step, "model_name", model.remove("name"));
        let effort = model
            .remove("reasoning_effort")
            .or_else(|| model.remove("reasoning_budget"));
        put(&mut step, "reasoning_effort", effort);
    }

    let (mut tool_calls, mut results) = (Vec::new(), Vec::new());
    let (mut nested_calls, mut nested_results) = (Vec::new(), Vec::new());
    for action in actions {
        let action = map_action(object(action), context);
        if !is_agent || action.is_observation {
            // v1 has no tool calls outside agent steps: what came back is
            // context the step adds.
            results.extend(action.result.map(|mut result| {
                result.remove("source_call_id");
                Value::Object(result)
            }));
        } else if action.is_nested && !context.from_v1 {
            nested_calls.push(action.call);
            nested_results.extend(action.result.map(Value::Object));
        } else {
            tool_calls.push(action.call);
            results.extend(action.result.map(Value::Object));
        }
    }

    let compaction = take_object(&mut step, "compaction");
    let mut compaction_step = None;
    if !compaction.is_empty() {
        if source == "system" || context.from_v1 {
            map_compaction(
                compaction,
                context.from_v1,
                &mut extra,
                &mut content,
                &mut results,
            );
        } else {
            compaction_step = separate_compaction(compaction, &mut content);
        }
    }

    let mut out = Object::new();
    put(&mut out, "step_id", step_id);
    out.insert("source".to_string(), json!(source));
    let timestamp = if is_agent {
        end.or(start)
    } else {
        start.or(end)
    };
    put(&mut out, "timestamp", timestamp);
    if is_agent {
        put(&mut out, ORDERED_CONTENT, content.ordered());
    }
    out.insert("message".to_string(), content.message());
    put(&mut out, "reasoning_content", content.reasoning());
    for key in ["model_name", "reasoning_effort"] {
        put(&mut out, key, step.remove(key));
    }
    if context.is_copied(&step) {
        out.insert("is_copied_context".to_string(), json!(true));
    }
    put(&mut out, "llm_call_count", carried.remove("llm_call_count"));
    if !tool_calls.is_empty() {
        out.insert("tool_calls".to_string(), Value::Array(tool_calls));
    }
    if !results.is_empty() {
        out.insert("observation".to_string(), json!({"results": results}));
    }
    if is_agent && !metrics.is_empty() {
        out.insert("metrics".to_string(), map_metrics(metrics));
    }
    if !lmnr.is_empty() {
        extra.insert("lmnr".to_string(), Value::Object(lmnr));
    }
    if !extra.is_empty() {
        out.insert("extra".to_string(), Value::Object(extra));
    }

    let mut steps = vec![Value::Object(out)];
    if !nested_calls.is_empty() {
        steps.push(json!({
            "source": "agent",
            "message": "",
            "llm_call_count": 0,
            "tool_calls": nested_calls,
            "observation": {"results": nested_results},
            "extra": {"lmnr": {"synthetic": true}},
        }));
    }
    steps.extend(compaction_step);
    if let [step, added @ ..] = steps.as_mut_slice() {
        for key in ["step_id", "timestamp", "is_copied_context"] {
            if let Some(value) = step.get(key) {
                for added in added.iter_mut() {
                    added[key] = value.clone();
                }
            }
        }
    }
    steps
}

/// When the model's call ended, if the step says how long it took.
fn call_end(start: Option<&Value>, duration_ms: Option<&Value>) -> Option<String> {
    let start = DateTime::parse_from_rfc3339(start?.as_str()?).ok()?;
    let ms = duration_ms?
        .as_f64()
        .filter(|ms| (0.0..=MAX_DURATION_MS).contains(ms))?;
    let end = start.checked_add_signed(Duration::microseconds((ms * 1000.0) as i64))?;
    Some(
        end.with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::AutoSi, true),
    )
}

/// The step's model over the trajectory's: `model_name` and `reasoning_effort`
/// go on the step, the rest in `lmnr`.
fn map_model(mut own: Object, default: &Object, step: &mut Object, lmnr: &mut Object) {
    let name = own.remove("name");
    // Another model's settings are not this one's.
    let is_default = name.is_none() || name.as_ref() == default.get("name");
    let mut take = |key: &str| {
        own.remove(key)
            .or_else(|| default.get(key).filter(|_| is_default).cloned())
            .filter(|value| !value.is_null())
    };
    put(lmnr, "provider", take("provider"));
    let budget = take("reasoning_budget");
    put(
        step,
        "reasoning_effort",
        take("reasoning_effort").or(budget),
    );
    put(step, "model_name", name);
    let request: Object = take_object(&mut own, "parameters")
        .into_iter()
        // `request` is keyed by the suffix of `gen_ai.request.*`.
        .map(|(key, value)| match key.as_str() {
            "max_output_tokens" => ("max_tokens".to_string(), value),
            _ => (key, value),
        })
        .collect();
    if !request.is_empty() {
        lmnr.insert("request".to_string(), Value::Object(request));
    }
}

fn map_metrics(mut metrics: Object) -> Value {
    let mut out = Object::new();
    let mut extra = take_object(&mut take_carried(&mut metrics), "extra");
    for (key, v1_key) in [
        ("input_tokens", "prompt_tokens"),
        ("output_tokens", "completion_tokens"),
        ("cache_read_tokens", "cached_tokens"),
        ("cost_usd", "cost_usd"),
    ] {
        put(&mut out, v1_key, metrics.remove(key).map(number));
    }
    for (key, v1_key) in [
        ("cache_write_tokens", "cache_creation_input_tokens"),
        ("reasoning_tokens", "reasoning_tokens"),
    ] {
        put(&mut extra, v1_key, metrics.remove(key).map(number));
    }
    if !extra.is_empty() {
        out.insert("extra".to_string(), Value::Object(extra));
    }
    Value::Object(out)
}

/// What v1 has no field for goes in `extra`, as its spec asks.
fn map_final_metrics(mut totals: Object) -> Value {
    let mut out = Object::new();
    let mut extra = take_object(&mut take_carried(&mut totals), "extra");
    for (key, v1_key) in [
        ("total_input_tokens", "total_prompt_tokens"),
        ("total_output_tokens", "total_completion_tokens"),
        ("total_cache_read_tokens", "total_cached_tokens"),
        ("total_cost_usd", "total_cost_usd"),
        ("total_steps", "total_steps"),
    ] {
        put(&mut out, v1_key, totals.remove(key).map(number));
    }
    extra.extend(totals);
    if !extra.is_empty() {
        out.insert("extra".to_string(), Value::Object(extra));
    }
    Value::Object(out)
}

struct MappedAction {
    call: Value,
    result: Option<Object>,
    /// How the converter keeps a v1 result that no tool call claims.
    is_observation: bool,
    is_nested: bool,
}

fn map_action(mut action: Object, context: &StepContext) -> MappedAction {
    let mut carried = take_carried(&mut action);
    let id = take_text(&mut action, "action_id").unwrap_or_default();
    let name = action.remove("name").unwrap_or_else(|| json!("tool"));
    let is_observation =
        action.get("type") == Some(&json!("internal")) && name == json!("observation");

    let mut call_extra = take_object(&mut carried, "tool_call_extra");
    let mut result_extra = take_object(&mut carried, "observation_extra");
    let errored = action.get("errored").and_then(Value::as_bool);
    let mut llm_call = None;
    if !context.from_v1 {
        let mut lmnr = Object::new();
        for key in ["start_time", "end_time"] {
            put(&mut lmnr, key, action.remove(key));
        }
        call_extra.insert("lmnr".to_string(), Value::Object(lmnr));
        llm_call = map_llm_call(&mut action);
        let mut lmnr = Object::new();
        set_failure(&mut lmnr, action.remove("error"), errored, "ToolError");
        if !lmnr.is_empty() {
            result_extra.insert("lmnr".to_string(), Value::Object(lmnr));
        }
    }

    let refs = subagent_refs(&id, &mut action, &mut carried, context);
    let has_output = is_set(&action, "output");
    let result = (has_output || !refs.is_empty() || !result_extra.is_empty()).then(|| {
        let mut result = Object::new();
        result.insert("source_call_id".to_string(), json!(id));
        if has_output {
            let mut content = Content::default();
            for part in take_list(&mut action, "output") {
                content.add(object(part));
            }
            result.insert("content".to_string(), content.message());
        }
        if !refs.is_empty() {
            result.insert("subagent_trajectory_ref".to_string(), Value::Array(refs));
        }
        if !result_extra.is_empty() {
            result.insert("extra".to_string(), Value::Object(result_extra));
        }
        result
    });
    let mut call = Object::new();
    call.insert("tool_call_id".to_string(), json!(id));
    call.insert("function_name".to_string(), name);
    let arguments = action.remove("arguments").filter(|value| !value.is_null());
    call.insert(
        "arguments".to_string(),
        arguments.unwrap_or_else(|| json!({})),
    );
    put(&mut call, LLM_CALL, llm_call);
    if !call_extra.is_empty() {
        call.insert("extra".to_string(), Value::Object(call_extra));
    }
    MappedAction {
        call: Value::Object(call),
        result,
        is_observation,
        is_nested: is_set(&action, "parent_action_id"),
    }
}

/// The model call an action made itself, which v2 only knows by its usage.
fn map_llm_call(action: &mut Object) -> Option<Value> {
    let mut metrics = take_object(action, "metrics");
    if metrics.is_empty() {
        return None;
    }
    let (mut step, mut lmnr) = (Object::new(), Object::new());
    let model = take_object(action, "model");
    map_model(model, &Object::new(), &mut step, &mut lmnr);
    put(&mut lmnr, "response_id", metrics.remove("response_id"));
    step.insert("metrics".to_string(), map_metrics(metrics));
    step.insert("extra".to_string(), json!({"lmnr": lmnr}));
    Some(Value::Object(step))
}

/// The trajectories an action spawned, as either side of the link names them.
fn subagent_refs(
    id: &str,
    action: &mut Object,
    carried: &mut Object,
    context: &StepContext,
) -> Vec<Value> {
    let mut refs = take_list(carried, "subagent_trajectory_ref");
    if refs.is_empty() {
        let mut subagent = take_object(&mut take_object(action, "canonical"), "subagent");
        let mut reference = Object::new();
        put(
            &mut reference,
            "trajectory_id",
            subagent.remove("trajectory_id"),
        );
        put(&mut reference, "trajectory_path", subagent.remove("uri"));
        if !reference.is_empty() {
            refs.push(Value::Object(reference));
        }
    }
    for child in context.spawned.get(id).into_iter().flatten() {
        if !refs
            .iter()
            .any(|r| reader::text(r, "trajectory_id") == Some(child))
        {
            refs.push(json!({"trajectory_id": child}));
        }
    }
    refs
}

/// As v1's `context_management`: the result's content is what the agent is left
/// with.
fn map_compaction(
    mut compaction: Object,
    from_v1: bool,
    extra: &mut Object,
    content: &mut Content,
    results: &mut Vec<Value>,
) {
    let boundary = compaction.remove("boundary").unwrap_or_default();
    let summary = take_text(&mut compaction, "summary");
    let replaces = boundary == json!("replace");
    extra
        .entry("context_management")
        .or_insert_with(|| json!({"type": compaction.remove("trigger"), "boundary": boundary}));
    let mut refs = take_list(
        &mut take_carried(&mut compaction),
        "subagent_trajectory_ref",
    );
    let mut result = Object::new();
    if let Some(summary) = summary {
        let text = json!({"type": "text", "text": summary});
        // The converter takes its summary from a v1 result, else the message.
        let is_kept = from_v1
            && (results.iter().any(|result| result.get("content").is_some())
                || content.parts == std::slice::from_ref(&text));
        if replaces && !is_kept {
            result.insert("content".to_string(), json!(summary));
        }
        if content.parts.is_empty() {
            content.push_summary(text);
        }
    }
    if refs.is_empty() {
        let id = take_text(&mut compaction, "compaction_trajectory_id");
        refs.extend(id.map(|id| json!({"trajectory_id": id})));
    }
    if !refs.is_empty() {
        result.insert("subagent_trajectory_ref".to_string(), Value::Array(refs));
    }
    if !result.is_empty() {
        // The context begins with the summary, whatever else the step adds.
        results.insert(0, Value::Object(result));
    }
}

/// A `system` step for the compaction of a step with content of its own, whose
/// results belong to its tool calls. The model that compacts may give the
/// summary only as its answer. `None` without a summary: there is nothing to go
/// on from.
fn separate_compaction(mut compaction: Object, content: &mut Content) -> Option<Value> {
    let texts = content.parts.iter().filter_map(|p| reader::text(p, "text"));
    let answer = texts.collect::<Vec<_>>().join("\n");
    let summary = take_text(&mut compaction, "summary").unwrap_or(answer);
    if summary.is_empty() {
        return None;
    }
    if content.parts.is_empty() {
        content.push_summary(json!({"type": "text", "text": summary}));
    }
    compaction.insert("summary".to_string(), json!(summary));

    let (mut extra, mut results) = (Object::new(), Vec::new());
    let mut message = Content::default();
    map_compaction(compaction, false, &mut extra, &mut message, &mut results);
    Some(json!({
        "source": "system",
        "message": message.message(),
        "observation": {"results": results},
        "extra": extra,
    }))
}

/// lmnr-atif's `status` and `error`, from v2's `error` and `errored`.
fn set_failure(lmnr: &mut Object, error: Option<Value>, errored: Option<bool>, kind: &str) {
    let mut error = object(error.unwrap_or_default());
    if error.is_empty() && errored != Some(true) {
        if errored == Some(false) {
            lmnr.insert("status".to_string(), json!("ok"));
        }
        return;
    }
    let kind = take_text(&mut error, "code").unwrap_or_else(|| kind.to_string());
    let message = take_text(&mut error, "message").unwrap_or_default();
    lmnr.insert("status".to_string(), json!("error"));
    lmnr.insert(
        "error".to_string(),
        json!({"type": kind, "message": message}),
    );
}

/// A v2 content list. v1 keeps the reasoning, the message and the tool calls
/// apart.
#[derive(Default)]
struct Content {
    parts: Vec<Value>,
    reasoning: Vec<String>,
    /// How the list mixed them.
    order: Vec<Slot>,
}

/// Ordered as v1 reads.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Slot {
    /// Index into `reasoning`.
    Reasoning(usize),
    /// Index into `parts`.
    Part(usize),
    /// Its position in the list, and its action's id.
    Action(usize, String),
}

impl Content {
    fn push(&mut self, part: Value) {
        self.order.push(Slot::Part(self.parts.len()));
        self.parts.push(part);
    }

    /// For a compaction's summary, which the list doesn't have: before the
    /// calls, where v1 has the message.
    fn push_summary(&mut self, part: Value) {
        let is_action = |slot: &Slot| matches!(slot, Slot::Action(..));
        let position = self.order.iter().position(is_action);
        let position = position.unwrap_or(self.order.len());
        self.order.insert(position, Slot::Part(self.parts.len()));
        self.parts.push(part);
    }

    /// By payload, since `type` may be missing.
    fn add(&mut self, mut part: Object) {
        if let Some(Value::String(text)) = part.remove("text") {
            self.push(json!({"type": "text", "text": text}));
        } else if is_set(&part, "reasoning") {
            // Without a text it is only the provider's signature.
            let mut reasoning = take_object(&mut part, "reasoning");
            if let Some(text) = take_text(&mut reasoning, "text") {
                self.order.push(Slot::Reasoning(self.reasoning.len()));
                self.reasoning.push(text);
            }
        } else if let Some(data) = part.remove("data") {
            self.push(json!({"type": "text", "text": data.to_string()}));
        } else if is_set(&part, "source") {
            let mut source = take_object(&mut part, "source");
            let path = take_text(&mut source, "uri")
                .or_else(|| take_text(&mut source, "filename"))
                .or_else(|| take_text(&mut source, "digest"));
            let kind = take_text(&mut part, "type").unwrap_or_else(|| "attachment".to_string());
            let media_type = source.remove("media_type");
            self.push(json!({"type": kind, "source": {"media_type": media_type, "path": path}}));
        } else if let Some(id) = take_text(&mut part, "action_id") {
            self.order.push(Slot::Action(self.order.len(), id));
        }
    }

    /// The whole list, unless it is in v1's order.
    fn ordered(&self) -> Option<Value> {
        if self.order.is_sorted() {
            return None;
        }
        let parts = self.order.iter().map(|slot| match slot {
            Slot::Reasoning(index) => {
                json!({"type": "reasoning", "text": self.reasoning[*index]})
            }
            Slot::Part(index) => self.parts[*index].clone(),
            Slot::Action(_, id) => json!({"type": "tool_call", "tool_call_id": id}),
        });
        Some(parts.collect())
    }

    /// A lone text is a string, as v1 producers write it.
    fn message(&mut self) -> Value {
        match self.parts.as_mut_slice() {
            [] => json!(""),
            [part] if reader::text(part, "type") == Some("text") => part["text"].take(),
            _ => Value::Array(std::mem::take(&mut self.parts)),
        }
    }

    fn reasoning(&self) -> Option<String> {
        (!self.reasoning.is_empty()).then(|| self.reasoning.join("\n\n"))
    }
}

fn object(value: Value) -> Object {
    match value {
        Value::Object(map) => map,
        _ => Object::new(),
    }
}

fn take_object(map: &mut Object, key: &str) -> Object {
    object(map.remove(key).unwrap_or_default())
}

fn take_list(map: &mut Object, key: &str) -> Vec<Value> {
    match map.remove(key) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

fn take_text(map: &mut Object, key: &str) -> Option<String> {
    match map.remove(key) {
        Some(Value::String(text)) if !text.is_empty() => Some(text),
        _ => None,
    }
}

/// The v1 fields the `atif` package kept for `map`.
fn take_carried(map: &mut Object) -> Object {
    take_object(&mut take_object(map, "extensions"), V1_NAMESPACE)
}

fn is_set(map: &Object, key: &str) -> bool {
    map.get(key).is_some_and(|value| !value.is_null())
}

fn put(map: &mut Object, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value.map(Into::into).filter(|value| !value.is_null()) {
        map.insert(key.to_string(), value);
    }
}

/// Protobuf's JSON encoders write 64-bit integers as strings, which the spec
/// asks readers to accept.
fn number(value: Value) -> Value {
    match value.as_str().and_then(|text| text.parse::<i64>().ok()) {
        Some(number) => json!(number),
        None => value,
    }
}

fn whole(value: Option<&Value>) -> Option<i64> {
    number(value?.clone()).as_i64()
}

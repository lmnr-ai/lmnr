//! ATIF trajectory, in the v1 shape → Laminar spans. Follows the Harbor plugin's converter
//! (lmnr-python `integrations/harbor/trajectory.py`), so a trajectory looks the
//! same whether the SDK replays it or it is uploaded:
//!
//! - the trajectory is a root span named after the agent;
//! - every agent step that called a model is an LLM span whose input is the
//!   conversation so far and whose output is the assistant message;
//! - every tool call is a TOOL span, with the subagents it spawned under it;
//! - a trajectory that marks its turns is a trace per turn, each with its own
//!   root span; a call's input still starts at the first turn;
//! - lmnr-atif fields give exact inputs, times, tools and errors. Without them
//!   an LLM call runs from the previous step's timestamp to its own, and
//!   siblings that would tie are nudged apart.
//!
//! An LLM span's input repeats the whole history, so building them all up front
//! takes O(steps²) memory. Spans hold a [`Conversation`] into shared messages
//! instead, and [`ConvertedTrajectory::spans_of`] hands each span references to
//! its messages, so the producer hashes a message once however many calls read
//! it.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    document::turn_trace_id,
    messages::{
        arguments, assistant_message, content, content_text, lmnr_message, observation_messages,
        step_messages, system_message,
    },
    reader::{self, Extension, INHERITS_BEFORE_STEP, LLM_CALL, RecordedError},
};
use crate::{
    api::v1::traces::RabbitMqSpanMessage,
    db::{
        events::{Event, EventSource},
        spans::{Span, SpanType},
    },
    trace_imports::attributes::{
        ASSOCIATION_SESSION_ID, GEN_AI_REQUEST_MODEL, GEN_AI_REQUEST_REASONING_LEVEL,
        GEN_AI_RESPONSE_FINISH_REASONS, GEN_AI_RESPONSE_ID, GEN_AI_RESPONSE_MODEL, GEN_AI_SYSTEM,
        GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS, GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS,
        GEN_AI_USAGE_COST, GEN_AI_USAGE_INPUT_COST, GEN_AI_USAGE_INPUT_TOKENS,
        GEN_AI_USAGE_OUTPUT_COST, GEN_AI_USAGE_OUTPUT_TOKENS, GEN_AI_USAGE_REASONING_OUTPUT_TOKENS,
        LLM_USAGE_TOTAL_TOKENS,
    },
    traces::{
        dedup::{
            shared::{SharedContent, SharedMessage},
            tools::HashedTools,
        },
        span_attributes::{ASSOCIATION_PROPERTIES_PREFIX, SPAN_IDS_PATH, SPAN_PATH, SPAN_TYPE},
        spans::SpanAttributes,
    },
};

/// The trace view orders siblings by start time in milliseconds.
const ORDER_GAP_NS: i64 = 1_000_000;
/// A ref may point at any embedded trajectory of an enclosing document, so a
/// chain of them can nest deeper than the JSON itself.
const MAX_SUBAGENT_DEPTH: usize = super::file::MAX_DEPTH;
/// Links a converted span to the span it was recorded from (lmnr-atif
/// `span_id`), as the Harbor plugin names it.
const SOURCE_SPAN_ID: &str = "lmnr.trajectory.source_span_id";
const ROOT_SCOPE: &str = "root";

pub struct ConvertOptions {
    pub project_id: Uuid,
    /// The trajectory's trace. Its turns, if it marks any, derive theirs from it.
    pub trace_id: Uuid,
    /// When a trajectory without any timestamp is taken to have run.
    pub received_at: DateTime<Utc>,
}

/// One of the traces a trajectory converts to.
pub struct ConvertedTrace {
    /// The turn it holds, when the trajectory marks its turns.
    pub turn_id: Option<String>,
    pub trace_id: Uuid,
    pub start_time: DateTime<Utc>,
    /// Those the sink writes.
    pub span_count: usize,
    spans: Range<usize>,
}

#[cfg(test)]
impl ConvertedTrace {
    pub fn with_span_count(span_count: usize) -> Self {
        Self {
            turn_id: None,
            trace_id: Uuid::nil(),
            start_time: DateTime::default(),
            span_count,
            spans: 0..span_count,
        }
    }
}

pub struct ConvertedTrajectory {
    /// One, or one per turn in the trajectory's order.
    pub traces: Vec<ConvertedTrace>,
    spans: Vec<PendingSpan>,
    /// Each trajectory's steps as messages.
    logs: Vec<Vec<Arc<SharedMessage>>>,
    /// Message lists that don't come from the log: system prompts and the
    /// conversations that replaced one.
    lists: Vec<Vec<Arc<SharedMessage>>>,
    tool_sets: Vec<Arc<HashedTools>>,
}

impl ConvertedTrajectory {
    #[cfg(test)]
    pub fn spans(&self) -> impl Iterator<Item = RabbitMqSpanMessage> {
        self.spans.iter().map(|pending| self.build(pending))
    }

    /// The spans of some of [`Self::traces`], in the order given.
    pub fn spans_of<'s>(
        &'s self,
        traces: &[&ConvertedTrace],
    ) -> impl Iterator<Item = RabbitMqSpanMessage> + use<'s> {
        let indexes: Vec<usize> = traces.iter().flat_map(|t| t.spans.clone()).collect();
        indexes
            .into_iter()
            .map(|index| self.build(&self.spans[index]))
    }

    fn build(&self, pending: &PendingSpan) -> RabbitMqSpanMessage {
        let mut span = pending.span.clone();
        let mut shared = SharedContent {
            input: None,
            tools: pending.tools.map(|tools| self.tool_sets[tools].clone()),
        };
        if let Some(Conversation { prompt, history }) = &pending.conversation {
            let mut input = Vec::new();
            if let Some(prompt) = prompt {
                input.extend_from_slice(&self.lists[*prompt]);
            }
            for segment in history.base.iter().copied().chain([history.own_segment()]) {
                input.extend_from_slice(match segment {
                    Segment::List(list) => &self.lists[list],
                    Segment::Log { log, start, end } => &self.logs[log][start..end],
                });
            }
            if input.is_empty() {
                span.input = Some(json!([]));
            } else {
                shared.input = Some(input);
            }
        }
        RabbitMqSpanMessage {
            span,
            shared,
            ..Default::default()
        }
    }
}

fn shared_messages(messages: Vec<Value>) -> impl Iterator<Item = Arc<SharedMessage>> {
    messages
        .into_iter()
        .map(|message| Arc::new(SharedMessage::new(message)))
}

/// An LLM call's input: its system prompt (an index into `lists`), then the
/// history.
#[derive(Clone)]
struct Conversation {
    prompt: Option<usize>,
    history: History,
}

/// What an agent has read so far: what its own log goes on from, then a range
/// of that log.
#[derive(Clone)]
struct History {
    /// The conversation that replaced its start, or the parent's history a
    /// branch shares. Shared itself, so keeping one per step is cheap.
    base: Arc<[Segment]>,
    log: usize,
    start: usize,
    end: usize,
}

#[derive(Clone, Copy)]
enum Segment {
    List(usize),
    Log {
        log: usize,
        start: usize,
        end: usize,
    },
}

impl History {
    fn own_segment(&self) -> Segment {
        Segment::Log {
            log: self.log,
            start: self.start,
            end: self.end,
        }
    }

    /// Restarts from `base`; the log goes on after it.
    fn replace(&mut self, base: usize) {
        self.base = Arc::new([Segment::List(base)]);
        self.start = self.end;
    }
}

/// Where a trajectory stood before one of its steps.
struct Point {
    step_id: Option<i64>,
    ns: i64,
    prompt: Option<usize>,
    history: History,
}

struct PendingSpan {
    span: Span,
    conversation: Option<Conversation>,
    /// Index into `tool_sets`.
    tools: Option<usize>,
}

/// Where new spans attach: their parent and its path.
#[derive(Clone, Default)]
struct Placement {
    parent_span_id: Option<Uuid>,
    path: Vec<String>,
    ids_path: Vec<String>,
}

impl Placement {
    fn child(&self, span_id: Uuid, name: &str) -> Placement {
        let mut child = self.clone();
        child.parent_span_id = Some(span_id);
        child.path.push(name.to_string());
        child.ids_path.push(span_id.to_string());
        child
    }
}

/// One trajectory being converted: the root or a subagent.
#[derive(Clone)]
struct Level<'t> {
    trajectory: &'t Value,
    ext: Option<Extension<'t>>,
    /// Prefix of the ids of this trajectory's spans.
    scope: String,
    depth: usize,
    /// Index into `logs` and `points`.
    log: usize,
    placement: Placement,
    /// This document's embedded trajectories by id. A ref can also name one of
    /// a document around it.
    subagents: HashMap<&'t str, &'t Value>,
    parent: Option<&'t Level<'t>>,
}

/// How far a trajectory's steps are converted. Turns go on from one another.
struct Progress {
    /// `system` steps the trajectory starts with, when they are its prompt.
    leading: usize,
    prompt: Option<usize>,
    history: History,
    /// The time of the last step.
    ns: i64,
}

/// Keeps siblings' start times in the trajectory's order.
#[derive(Default)]
struct SiblingOrder {
    last_start: Option<i64>,
    tools_end: Option<i64>,
}

impl SiblingOrder {
    fn after_last_start(&self, ns: i64) -> i64 {
        not_before(ns, self.last_start)
    }

    /// The next LLM call also waits for the previous step's tools.
    fn llm_start(&self, ns: i64) -> i64 {
        not_before(self.after_last_start(ns), self.tools_end)
    }

    fn record_start(&mut self, ns: i64) {
        self.last_start = self.last_start.max(Some(ns));
    }

    fn record_tool(&mut self, start: i64, end: i64) {
        self.record_start(start);
        self.tools_end = self.tools_end.max(Some(end));
    }
}

fn not_before(ns: i64, previous: Option<i64>) -> i64 {
    previous.map_or(ns, |previous| ns.max(previous.saturating_add(ORDER_GAP_NS)))
}

struct SpanDraft {
    /// Unique in the trajectory; the span id derives from it.
    scope: String,
    name: String,
    span_type: SpanType,
    start_ns: i64,
    end_ns: i64,
    input: Option<Value>,
    output: Option<Value>,
    attributes: HashMap<String, Value>,
}

struct Converter<'o> {
    options: &'o ConvertOptions,
    /// Whether the root is split into turns.
    has_turns: bool,
    /// The trace being converted: a turn's, or the trajectory's.
    trace_id: Uuid,
    /// Set on every span: ingestion groups a trace's content by session.
    session_id: Option<String>,
    spans: Vec<PendingSpan>,
    logs: Vec<Vec<Arc<SharedMessage>>>,
    /// Per trajectory, a point per step and one after the last.
    points: Vec<Vec<Point>>,
    lists: Vec<Vec<Arc<SharedMessage>>>,
    /// Lists already built, by the address of the JSON they come from: many
    /// steps can `$ref` one definition.
    lists_by_source: HashMap<*const Value, usize>,
    tool_sets: Vec<Arc<HashedTools>>,
    tool_sets_by_source: HashMap<*const Vec<Value>, usize>,
    /// Embedded trajectories already converted. Each is converted once, so
    /// refs can't form a cycle or multiply the output.
    converted: HashSet<*const Value>,
}

/// `trajectory` must have passed [`super::document::validate`].
pub fn convert_trajectory(trajectory: &Value, options: &ConvertOptions) -> ConvertedTrajectory {
    let ext = Extension::read(trajectory, None);
    let turns = reader::turns(trajectory, ext.as_ref());
    let mut converter = Converter {
        options,
        has_turns: !turns.is_empty(),
        trace_id: options.trace_id,
        session_id: laminar_session_id(trajectory, ext.as_ref()),
        spans: Vec::new(),
        logs: Vec::new(),
        points: Vec::new(),
        lists: Vec::new(),
        lists_by_source: HashMap::new(),
        tool_sets: Vec::new(),
        tool_sets_by_source: HashMap::new(),
        converted: HashSet::new(),
    };
    let start_ns = time_range(reader::list(trajectory, "steps"), ext.as_ref())
        .map(|(start, _)| start)
        .unwrap_or_else(|| options.received_at.timestamp_nanos_opt().unwrap_or(0));

    let mut attributes = trajectory_attributes(trajectory, ext.as_ref());
    for (key, field) in [
        ("atif_trajectory_id", "trajectory_id"),
        ("atif_session_id", "session_id"),
    ] {
        if let Some(id) = reader::text(trajectory, field) {
            attributes.insert(
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata.{key}"),
                json!(id),
            );
        }
    }
    let mut traces = Vec::new();
    if turns.is_empty() {
        converter.trajectory_span(
            trajectory,
            ext,
            None,
            &Placement::default(),
            ROOT_SCOPE.to_string(),
            (start_ns, start_ns),
            attributes,
        );
        traces.push(converter.trace(None, 0));
    } else {
        // They count the whole conversation.
        attributes.remove("atif.final_metrics");
        let level = converter.level(
            trajectory,
            ext,
            None,
            &Placement::default(),
            ROOT_SCOPE.to_string(),
        );
        let mut progress = converter.progress(&level, start_ns);
        for turn in turns {
            converter.trace_id = turn_trace_id(options.trace_id, turn.id);
            let mut attributes = attributes.clone();
            attributes.insert(
                format!("{ASSOCIATION_PROPERTIES_PREFIX}.metadata.atif_turn_id"),
                json!(turn.id),
            );
            let steps = &reader::list(trajectory, "steps")[turn.steps.clone()];
            let start_ns =
                time_range(steps, level.ext.as_ref()).map_or(progress.ns, |(start, _)| start);
            // Not the end of the turn before, which can be long ago.
            progress.ns = start_ns;
            let first_span = converter.spans.len();
            converter.steps_span(
                &level,
                &mut progress,
                turn.steps,
                (start_ns, start_ns),
                attributes,
            );
            traces.push(converter.trace(Some(turn.id.to_string()), first_span));
        }
    }
    ConvertedTrajectory {
        traces,
        spans: converter.spans,
        logs: converter.logs,
        lists: converter.lists,
        tool_sets: converter.tool_sets,
    }
}

impl<'o> Converter<'o> {
    /// The span of a whole trajectory (the root or a subagent) with everything
    /// under it. Returns its end, which covers its children.
    #[allow(clippy::too_many_arguments)]
    fn trajectory_span<'t>(
        &mut self,
        trajectory: &'t Value,
        ext: Option<Extension<'t>>,
        parent: Option<&'t Level<'t>>,
        placement: &Placement,
        scope: String,
        (start_ns, end_ns): (i64, i64),
        attributes: HashMap<String, Value>,
    ) -> i64 {
        let level = self.level(trajectory, ext, parent, placement, scope);
        let mut progress = self.progress(&level, start_ns);
        let steps = 0..reader::list(trajectory, "steps").len();
        self.steps_span(&level, &mut progress, steps, (start_ns, end_ns), attributes)
    }

    /// The trace of the spans from `first_span` on.
    fn trace(&self, turn_id: Option<String>, first_span: usize) -> ConvertedTrace {
        let spans = &self.spans[first_span..];
        ConvertedTrace {
            turn_id,
            trace_id: self.trace_id,
            start_time: spans
                .iter()
                .map(|pending| pending.span.start_time)
                .min()
                .unwrap_or_default(),
            span_count: spans.iter().filter(|p| p.span.should_save()).count(),
            spans: first_span..self.spans.len(),
        }
    }

    fn level<'t>(
        &mut self,
        trajectory: &'t Value,
        ext: Option<Extension<'t>>,
        parent: Option<&'t Level<'t>>,
        placement: &Placement,
        scope: String,
    ) -> Level<'t> {
        let subagents = reader::list(trajectory, "subagent_trajectories")
            .iter()
            .filter_map(|sub| Some((reader::text(sub, "trajectory_id")?, sub)))
            .collect();
        // Its own, since subagents are converted in between its steps.
        self.logs.push(Vec::new());
        self.points.push(Vec::new());
        Level {
            trajectory,
            ext,
            scope,
            depth: parent.map_or(0, |parent| parent.depth + 1),
            log: self.logs.len() - 1,
            placement: placement.clone(),
            subagents,
            parent,
        }
    }

    /// The span over some of a trajectory's steps, all of them or a turn's, with
    /// everything under it. Returns its end, which covers its children.
    fn steps_span(
        &mut self,
        level: &Level,
        progress: &mut Progress,
        range: Range<usize>,
        (start_ns, end_ns): (i64, i64),
        attributes: HashMap<String, Value>,
    ) -> i64 {
        let steps = &reader::list(level.trajectory, "steps")[range.clone()];
        let name = level
            .trajectory
            .get("agent")
            .and_then(|agent| reader::text(agent, "name"))
            .unwrap_or("agent")
            .to_string();

        // Reserved first so parents come before their children.
        let index = self.spans.len();
        let span = self.span(
            &level.placement,
            SpanDraft {
                scope: level.scope.clone(),
                name: name.clone(),
                span_type: SpanType::Default,
                start_ns,
                end_ns,
                input: steps_input(steps),
                output: steps_output(steps),
                attributes,
            },
        );
        let level = Level {
            placement: level.placement.child(span.span.span_id, &name),
            ..level.clone()
        };
        self.spans.push(span);
        self.steps(&level, progress, range);
        // The turn of a subagent that no step names is unknown. The last one would
        // be another each time the file grew, and store it again.
        if level.parent.is_some() || !self.has_turns {
            self.unreferenced_subagents(&level, progress);
        }

        let children = &self.spans[index + 1..];
        let start = children.iter().map(|s| s.span.start_time).min();
        let end = children.iter().map(|s| s.span.end_time).max();
        let span = &mut self.spans[index].span;
        span.start_time = start.map_or(span.start_time, |start| start.min(span.start_time));
        span.end_time = end.map_or(span.end_time, |end| end.max(span.end_time));
        span.end_time.timestamp_nanos_opt().unwrap_or(end_ns)
    }

    /// Before a trajectory's first step.
    fn progress(&mut self, level: &Level, start_ns: i64) -> Progress {
        let steps = reader::list(level.trajectory, "steps");
        let ext = level.ext.as_ref();
        let mut history = History {
            base: Arc::new([]),
            log: level.log,
            start: 0,
            end: 0,
        };
        let (leading, prompt) = match self.fork_point(level.parent, level.trajectory) {
            Some(point) => {
                let shared = point.history.base.iter().copied();
                history.base = shared.chain([point.history.own_segment()]).collect();
                // It starts mid-conversation: its first step is no prompt.
                (0, point.prompt)
            }
            None => {
                let leading = reader::leading_system_count(steps);
                let prompt = (leading > 0).then(|| {
                    let prompt = steps[..leading]
                        .iter()
                        .map(|step| system_message(step, ext))
                        .collect();
                    self.lists.push(shared_messages(prompt).collect());
                    self.lists.len() - 1
                });
                (leading, prompt)
            }
        };
        Progress {
            leading,
            prompt,
            history,
            ns: start_ns,
        }
    }

    fn steps<'t>(&mut self, level: &Level<'t>, progress: &mut Progress, range: Range<usize>) {
        let steps = reader::list(level.trajectory, "steps");
        let ext = level.ext.as_ref();
        let log = level.log;
        let Progress {
            leading,
            prompt: own_prompt,
            history,
            ns: prev_ns,
        } = progress;
        let (leading, own_prompt) = (*leading, *own_prompt);

        let mut order = SiblingOrder::default();
        for index in range {
            let step = &steps[index];
            let step_ns = timestamp_ns(step.get("timestamp")).unwrap_or(*prev_ns);
            // Position, not `step_id`: some producers count from 0 or repeat.
            let scope = format!("{}/step:{index}", level.scope);
            let is_agent = reader::source(step) == "agent";
            let is_copied = is_copied(step);

            self.points[log].push(Point {
                step_id: step.get("step_id").and_then(Value::as_i64),
                ns: *prev_ns,
                prompt: own_prompt,
                history: history.clone(),
            });

            // An override also starts the history of the calls after it (§6.4).
            if is_agent && let Some(messages) = reader::input_messages_override(step, ext) {
                history.replace(self.list(messages.as_ptr(), || {
                    messages.iter().map(|m| lmnr_message(m, ext)).collect()
                }));
            }

            let called_model = step.get("llm_call_count").and_then(Value::as_i64) != Some(0);
            if is_agent && !is_copied && called_model {
                let prompt = match reader::system_prompt_override(step, ext) {
                    Some(prompt) if is_empty(prompt) => None,
                    Some(prompt) => Some(self.list(prompt, || {
                        vec![json!({"role": "system", "content": content(Some(prompt))})]
                    })),
                    None => own_prompt,
                };
                let conversation = Conversation {
                    prompt,
                    history: history.clone(),
                };
                let bounds = exact_bounds(reader::fields(step, ext)).unwrap_or_else(|| {
                    let start = order.llm_start(*prev_ns);
                    (start, step_ns.max(start))
                });
                self.llm_span(level, step, &scope, conversation, bounds);
                order.record_start(bounds.0);
            }
            if !is_copied {
                self.tools_and_subagents(level, step, &scope, step_ns, &mut order);
            }

            if index < leading {
                // Part of the system prompt, not of the history.
            } else if reader::replaces_context(step) {
                // The agent keeps its system prompt: it is what the calls are
                // configured with, not context.
                let mut summary = observation_messages(step);
                summary.retain(|message| message["content"] != json!(""));
                if summary.is_empty() {
                    summary.push(system_message(step, ext));
                }
                self.lists.push(shared_messages(summary).collect());
                history.replace(self.lists.len() - 1);
            } else {
                self.logs[log].extend(shared_messages(step_messages(step, ext)));
                history.end = self.logs[log].len();
            }
            if !is_copied {
                *prev_ns = step_ns;
            }
        }
    }

    fn unreferenced_subagents(&mut self, level: &Level, progress: &Progress) {
        self.points[level.log].push(Point {
            step_id: None,
            ns: progress.ns,
            prompt: progress.prompt,
            history: progress.history.clone(),
        });

        // Embedded, but no step says what spawned them. They may have run at
        // any time, so they don't wait for the last step.
        let mut order = SiblingOrder::default();
        for (index, sub) in reader::list(level.trajectory, "subagent_trajectories")
            .iter()
            .enumerate()
        {
            let scope = format!("{}/sub:{index}", level.scope);
            self.subagent(level, sub, &level.placement, scope, progress.ns, &mut order);
        }
    }

    /// Where a branch that doesn't repeat its parent's steps left it. The parent
    /// may still be converting, so a later step falls back to its last point.
    fn fork_point(&self, parent: Option<&Level>, trajectory: &Value) -> Option<&Point> {
        let before = trajectory.get(INHERITS_BEFORE_STEP)?.as_i64()?;
        let points = &self.points[parent?.log];
        points
            .iter()
            .find(|point| point.step_id.is_some_and(|step_id| step_id >= before))
            .or(points.last())
    }

    fn list(&mut self, source: *const Value, build: impl FnOnce() -> Vec<Value>) -> usize {
        if let Some(&index) = self.lists_by_source.get(&source) {
            return index;
        }
        self.lists.push(shared_messages(build()).collect());
        self.lists_by_source.insert(source, self.lists.len() - 1);
        self.lists.len() - 1
    }

    fn llm_span(
        &mut self,
        level: &Level,
        step: &Value,
        scope: &str,
        conversation: Conversation,
        (start_ns, end_ns): (i64, i64),
    ) {
        let ext = level.ext.as_ref();
        let default_model = level
            .trajectory
            .get("agent")
            .and_then(|agent| reader::text(agent, "model_name"));
        let (model, attributes) = llm_attributes(step, default_model, ext);
        let mut pending = self.span(
            &level.placement,
            SpanDraft {
                scope: scope.to_string(),
                name: model.unwrap_or("llm").to_string(),
                span_type: SpanType::LLM,
                start_ns,
                end_ns,
                input: None,
                output: Some(json!([assistant_message(step, ext)])),
                attributes,
            },
        );
        pending.conversation = Some(conversation);
        let tools = reader::tool_definitions(level.trajectory, step, ext);
        pending.tools = tools.filter(|tools| !tools.is_empty()).map(|tools| {
            let sets = &mut self.tool_sets;
            *self
                .tool_sets_by_source
                .entry(tools as *const Vec<Value>)
                .or_insert_with(|| {
                    sets.push(Arc::new(HashedTools::new(tools.clone())));
                    sets.len() - 1
                })
        });
        if let Some(error) = reader::step_error(step, ext) {
            record_error(&mut pending.span, error);
        }
        self.spans.push(pending);
    }

    /// The step's tool calls with their results, and the subagents its results
    /// name: under the call that spawned them, else directly in the trajectory.
    fn tools_and_subagents<'t>(
        &mut self,
        level: &Level<'t>,
        step: &'t Value,
        scope: &str,
        step_ns: i64,
        order: &mut SiblingOrder,
    ) {
        let calls = match reader::source(step) {
            "agent" => reader::list(step, "tool_calls"),
            _ => &[],
        };
        let call_ids: HashSet<&str> = calls
            .iter()
            .filter_map(|call| reader::text(call, "tool_call_id"))
            .collect();
        let mut results_by_call: HashMap<&str, Vec<&'t Value>> = HashMap::new();
        let mut unattributed = Vec::new();
        for result in reader::results(step) {
            match reader::text(result, "source_call_id") {
                Some(id) if call_ids.contains(id) => {
                    results_by_call.entry(id).or_default().push(result)
                }
                _ => unattributed.push(result),
            }
        }

        for (index, call) in calls.iter().enumerate() {
            let mut results = reader::text(call, "tool_call_id")
                .and_then(|id| results_by_call.remove(id))
                .unwrap_or_default();
            if index == calls.len() - 1 {
                // Agents like terminus-2 record one terminal output per step,
                // the one left after its last call.
                results.append(&mut unattributed);
            }
            self.tool_span(
                level,
                call,
                &results,
                format!("{scope}/tool:{index}"),
                step_ns,
                order,
            );
        }

        // Without a call, e.g. the summarization subagents of a compaction step.
        for (index, sub) in unattributed
            .iter()
            .flat_map(|result| referenced(level, result))
            .enumerate()
        {
            let scope = format!("{scope}/sub:{index}");
            self.subagent(level, sub, &level.placement, scope, step_ns, order);
        }
    }

    fn tool_span<'t>(
        &mut self,
        level: &Level<'t>,
        call: &'t Value,
        results: &[&'t Value],
        scope: String,
        step_ns: i64,
        order: &mut SiblingOrder,
    ) {
        let ext = level.ext.as_ref();
        let lmnr = reader::fields(call, ext);
        let name = reader::text(call, "function_name").unwrap_or("tool");
        let subagents: Vec<&'t Value> = results
            .iter()
            .flat_map(|result| referenced(level, result))
            .collect();
        let exact = exact_bounds(lmnr);
        let (start_ns, end_ns) = exact.unwrap_or_else(|| {
            // ATIF doesn't say how long a tool ran, only when its subagents did.
            let ranges = subagents
                .iter()
                .filter(|sub| !self.converted.contains(&(**sub as *const Value)))
                .filter_map(|sub| subagent_range(sub, Extension::read(sub, ext).as_ref()));
            let (start, end) = ranges.fold((step_ns, step_ns), |(start, end), range| {
                (start.min(range.0), end.max(range.1))
            });
            let start = order.after_last_start(start);
            (start, end.max(start))
        });

        let mut attributes = HashMap::new();
        for (key, value) in [
            ("atif.tool_call_id", reader::text(call, "tool_call_id")),
            (SOURCE_SPAN_ID, reader::text(lmnr, "span_id")),
        ] {
            if let Some(value) = value {
                attributes.insert(key.to_string(), json!(value));
            }
        }
        if lmnr.get("mocked") == Some(&Value::Bool(true)) {
            attributes.insert("lmnr.span.mocked".to_string(), json!(true));
        }
        // Files beside the trajectory, which we never receive.
        let missing: Vec<&str> = results
            .iter()
            .flat_map(|result| reader::list(result, "subagent_trajectory_ref"))
            .filter(|reference| embedded(level, reference).is_none())
            .filter_map(|reference| reader::text(reference, "trajectory_path"))
            .collect();
        if !missing.is_empty() {
            attributes.insert("atif.subagent_trajectory_paths".to_string(), json!(missing));
        }

        let output = results
            .iter()
            .map(|result| content_text(result.get("content")))
            .collect::<Vec<_>>()
            .join("\n");
        let index = self.spans.len();
        let mut pending = self.span(
            &level.placement,
            SpanDraft {
                scope: scope.clone(),
                name: name.to_string(),
                span_type: SpanType::Tool,
                start_ns,
                end_ns,
                input: Some(arguments(call, ext)),
                output: (!results.is_empty()).then_some(Value::String(output)),
                attributes,
            },
        );
        if let Some(error) = results
            .iter()
            .find_map(|result| reader::result_error(result, ext))
        {
            record_error(&mut pending.span, error);
        }
        let placement = level.placement.child(pending.span.span_id, name);
        self.spans.push(pending);

        let mut children_end = end_ns;
        let mut children = SiblingOrder::default();
        for (k, sub) in subagents.into_iter().enumerate() {
            let scope = format!("{scope}/sub:{k}");
            let end = self.subagent(level, sub, &placement, scope, start_ns, &mut children);
            children_end = children_end.max(end.unwrap_or(end_ns));
        }
        let end_ns = if exact.is_none() {
            self.spans[index].span.end_time = DateTime::from_timestamp_nanos(children_end);
            children_end
        } else {
            end_ns
        };
        order.record_tool(start_ns, end_ns);

        // What it read and answered isn't recorded, only its usage.
        if let Some(step) = call.get(LLM_CALL) {
            let (model, attributes) = llm_attributes(step, None, ext);
            let pending = self.span(
                &placement,
                SpanDraft {
                    scope: format!("{scope}/llm"),
                    name: model.unwrap_or("llm").to_string(),
                    span_type: SpanType::LLM,
                    start_ns,
                    end_ns,
                    input: None,
                    output: None,
                    attributes,
                },
            );
            self.spans.push(pending);
        }
    }

    /// Converts an embedded trajectory unless it already was. Returns its end.
    fn subagent<'t>(
        &mut self,
        parent: &Level<'t>,
        trajectory: &'t Value,
        placement: &Placement,
        scope: String,
        floor_ns: i64,
        order: &mut SiblingOrder,
    ) -> Option<i64> {
        if parent.depth >= MAX_SUBAGENT_DEPTH || !self.converted.insert(trajectory) {
            return None;
        }
        let ext = Extension::read(trajectory, parent.ext.as_ref());
        let mut range = subagent_range(trajectory, ext.as_ref());
        // A discarded branch ran as soon as the run got to where it forked.
        if let (Some((start, _)), Some(point)) =
            (&mut range, self.fork_point(Some(parent), trajectory))
        {
            *start = point.ns.min(*start);
        }
        let start = order.after_last_start(range.map_or(floor_ns, |(start, _)| start));
        let end = range.map_or(start, |(_, end)| end.max(start));
        let mut attributes = trajectory_attributes(trajectory, ext.as_ref());
        if let Some(id) = reader::text(reader::fields(trajectory, ext.as_ref()), "agent_span_id") {
            attributes.insert(SOURCE_SPAN_ID.to_string(), json!(id));
        }
        let end = self.trajectory_span(
            trajectory,
            ext,
            Some(parent),
            placement,
            scope,
            (start, end),
            attributes,
        );
        order.record_tool(start, end);
        Some(end)
    }

    fn span(&self, placement: &Placement, draft: SpanDraft) -> PendingSpan {
        let span_id = self.span_id(&draft.scope);
        let own = placement.child(span_id, &draft.name);
        let mut attributes = draft.attributes;
        attributes.insert(SPAN_TYPE.to_string(), json!(draft.span_type.to_string()));
        attributes.insert(SPAN_PATH.to_string(), json!(own.path));
        attributes.insert(SPAN_IDS_PATH.to_string(), json!(own.ids_path));
        if let Some(session_id) = &self.session_id {
            attributes.insert(ASSOCIATION_SESSION_ID.to_string(), json!(session_id));
        }
        PendingSpan {
            span: Span {
                span_id,
                trace_id: self.trace_id,
                project_id: self.options.project_id,
                parent_span_id: placement.parent_span_id,
                name: draft.name,
                attributes: SpanAttributes::new(attributes),
                input: draft.input,
                output: draft.output,
                span_type: draft.span_type,
                start_time: DateTime::from_timestamp_nanos(draft.start_ns),
                end_time: DateTime::from_timestamp_nanos(draft.end_ns),
                ..Default::default()
            },
            conversation: None,
            tools: None,
        }
    }

    /// 8 bytes like an OTel span id, and the same for the same trajectory.
    fn span_id(&self, scope: &str) -> Uuid {
        let (high, _) = Uuid::new_v5(&self.trace_id, scope.as_bytes()).as_u64_pair();
        Uuid::from_u128(high as u128)
    }
}

fn embedded<'t>(level: &Level<'t>, reference: &Value) -> Option<&'t Value> {
    let id = reader::text(reference, "trajectory_id")?;
    std::iter::successors(Some(level), |level| level.parent)
        .find_map(|level| level.subagents.get(id).copied())
}

fn referenced<'t>(level: &Level<'t>, result: &Value) -> Vec<&'t Value> {
    reader::list(result, "subagent_trajectory_ref")
        .iter()
        .filter_map(|reference| embedded(level, reference))
        .collect()
}

/// Laminar reads a failed span off its `exception` event.
fn record_error(span: &mut Span, error: RecordedError) {
    span.events.push(Event {
        id: Uuid::new_v4(),
        span_id: span.span_id,
        project_id: span.project_id,
        timestamp: span.end_time,
        name: "exception".to_string(),
        attributes: json!({
            "exception.type": error.kind,
            "exception.message": error.message,
            "exception.stacktrace": error.stacktrace,
            "exception.escaped": true,
        }),
        trace_id: span.trace_id,
        source: EventSource::Code,
    });
}

/// lmnr-atif's `session_id` is the Laminar session, or the trace id when there
/// was none (§5). Plain ATIF's isn't used as one: producers write constants
/// like `"unknown"`, which would merge unrelated runs.
fn laminar_session_id(trajectory: &Value, ext: Option<&Extension>) -> Option<String> {
    let ext = ext.filter(|ext| !ext.is_core_only());
    let session_id = reader::text(trajectory, "session_id")?;
    let is_trace_id = reader::list(ext?.fields(), "trace_ids")
        .iter()
        .any(|id| id.as_str() == Some(session_id));
    (!is_trace_id).then(|| session_id.to_string())
}

fn trajectory_attributes(trajectory: &Value, ext: Option<&Extension>) -> HashMap<String, Value> {
    let mut attributes = HashMap::new();
    let mut set = |key: String, value: Option<&Value>| {
        if let Some(value) = value.filter(|value| !value.is_null()) {
            attributes.insert(key, value.clone());
        }
    };
    for key in [
        "schema_version",
        "trajectory_id",
        "session_id",
        "notes",
        "final_metrics",
        "continued_trajectory_ref",
    ] {
        set(format!("atif.{key}"), trajectory.get(key));
    }
    let agent = trajectory.get("agent").unwrap_or(&Value::Null);
    for key in ["version", "model_name", "extra"] {
        set(format!("atif.agent.{key}"), agent.get(key));
    }
    let mut extra: Map<String, Value> = trajectory
        .get("extra")
        .and_then(reader::as_object)
        .cloned()
        .unwrap_or_default();
    if ext.is_some() {
        // Its `defs` hold whole prompts and conversations.
        extra.remove("lmnr");
    }
    if let Some(ext) = ext.filter(|ext| !ext.is_core_only()) {
        for key in ["spec_version", "trace_ids", "exported", "complete"] {
            set(format!("lmnr.trajectory.{key}"), ext.fields().get(key));
        }
    }
    if !extra.is_empty() {
        set("atif.extra".to_string(), Some(&Value::Object(extra)));
    }
    attributes
}

/// Context from another trajectory, repeated so the calls' inputs are whole. It
/// didn't run here.
fn is_copied(step: &Value) -> bool {
    step.get("is_copied_context") == Some(&Value::Bool(true))
}

/// The steps that ran here, or all of them when none did.
fn own_steps(steps: &[Value]) -> impl DoubleEndedIterator<Item = &Value> {
    let all_copied = steps.iter().all(is_copied);
    steps
        .iter()
        .filter(move |step| all_copied || !is_copied(step))
}

/// The task: the first user message.
fn steps_input(steps: &[Value]) -> Option<Value> {
    own_steps(steps)
        .find(|step| reader::source(step) == "user")
        .map(|step| content(step.get("message")))
}

/// The answer: the last agent message with any text.
fn steps_output(steps: &[Value]) -> Option<Value> {
    own_steps(steps)
        .rev()
        .filter(|step| reader::source(step) == "agent")
        .map(|step| content_text(step.get("message")))
        .find(|text| !text.is_empty())
        .map(Value::String)
}

/// Earliest and latest times of the steps, including exact call and tool
/// bounds.
fn time_range(steps: &[Value], ext: Option<&Extension>) -> Option<(i64, i64)> {
    let mut range: Option<(i64, i64)> = None;
    let mut add = |value: Option<&Value>| {
        if let Some(ns) = timestamp_ns(value) {
            let (start, end) = range.unwrap_or((ns, ns));
            range = Some((start.min(ns), end.max(ns)));
        }
    };
    for step in own_steps(steps) {
        add(step.get("timestamp"));
        for value in std::iter::once(step).chain(reader::list(step, "tool_calls")) {
            let lmnr = reader::fields(value, ext);
            add(lmnr.get("start_time"));
            add(lmnr.get("end_time"));
        }
    }
    range
}

fn subagent_range(trajectory: &Value, ext: Option<&Extension>) -> Option<(i64, i64)> {
    time_range(reader::list(trajectory, "steps"), ext)
}

fn exact_bounds(lmnr: &Value) -> Option<(i64, i64)> {
    let start = timestamp_ns(lmnr.get("start_time"))?;
    let end = timestamp_ns(lmnr.get("end_time"))?;
    Some((start, end.max(start)))
}

/// ISO 8601; without an offset it is UTC. Times before 1970 are not real.
fn timestamp_ns(value: Option<&Value>) -> Option<i64> {
    let text = value?.as_str()?;
    let time = DateTime::parse_from_rfc3339(text)
        .map(|time| time.with_timezone(&Utc))
        .or_else(|_| {
            NaiveDateTime::parse_from_str(&text.replacen(' ', "T", 1), "%Y-%m-%dT%H:%M:%S%.f")
                .map(|time| time.and_utc())
        })
        .ok()?;
    time.timestamp_nanos_opt().filter(|ns| *ns >= 0)
}

/// LiteLLM-style `provider/model`.
/// The model of an agent step's call, and its span's attributes.
fn llm_attributes<'a>(
    step: &'a Value,
    default_model: Option<&'a str>,
    ext: Option<&Extension>,
) -> (Option<&'a str>, HashMap<String, Value>) {
    let lmnr = reader::fields(step, ext);
    let (own_provider, model) = split_model(reader::text(step, "model_name").or(default_model));
    // Some agents record the bare model the API returned; the agent's
    // `provider/model` has the provider.
    let provider = reader::text(lmnr, "provider")
        .or(own_provider)
        .or(split_model(default_model).0);

    let mut attributes = HashMap::new();
    let mut set = |key: &str, value: Option<Value>| {
        if let Some(value) = value.filter(|value| !value.is_null()) {
            attributes.insert(key.to_string(), value);
        }
    };
    set(GEN_AI_SYSTEM, provider.map(Value::from));
    set(GEN_AI_REQUEST_MODEL, model.map(Value::from));
    set(GEN_AI_RESPONSE_MODEL, model.map(Value::from));
    for (key, value) in lmnr
        .get("request")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        set(&format!("gen_ai.request.{key}"), Some(value.clone()));
    }
    match step.get("reasoning_effort") {
        Some(Value::String(level)) => set(GEN_AI_REQUEST_REASONING_LEVEL, Some(json!(level))),
        // ATIF also allows a number, which is not a level.
        other => set("gen_ai.request.reasoning_effort", other.cloned()),
    }
    set(
        GEN_AI_RESPONSE_FINISH_REASONS,
        reader::text(lmnr, "finish_reason").map(|reason| json!([reason])),
    );
    set(
        GEN_AI_RESPONSE_ID,
        reader::text(lmnr, "response_id").map(Value::from),
    );

    let metrics = step.get("metrics").unwrap_or(&Value::Null);
    let number = |key: &str| metrics.get(key).filter(|value| value.is_number());
    let tokens = |value: Option<&Value>| value.and_then(whole_number).map(Value::from);
    // ATIF's prompt_tokens includes cached ones, as Laminar's does.
    let input_tokens = number("prompt_tokens").and_then(whole_number);
    let output_tokens = number("completion_tokens").and_then(whole_number);
    set(GEN_AI_USAGE_INPUT_TOKENS, input_tokens.map(Value::from));
    set(GEN_AI_USAGE_OUTPUT_TOKENS, output_tokens.map(Value::from));
    if input_tokens.is_some() || output_tokens.is_some() {
        let total = input_tokens
            .unwrap_or(0)
            .saturating_add(output_tokens.unwrap_or(0));
        set(LLM_USAGE_TOTAL_TOKENS, Some(json!(total)));
    }
    set(
        GEN_AI_USAGE_CACHE_READ_INPUT_TOKENS,
        tokens(number("cached_tokens")),
    );
    set(GEN_AI_USAGE_COST, number("cost_usd").cloned());
    let usage = |key, bare_key| reader::usage(metrics, ext, key, bare_key);
    set(
        GEN_AI_USAGE_REASONING_OUTPUT_TOKENS,
        tokens(usage("reasoning_tokens", Some("reasoning_tokens"))),
    );
    set(
        GEN_AI_USAGE_CACHE_WRITE_INPUT_TOKENS,
        tokens(usage(
            "cache_creation_tokens",
            Some("cache_creation_input_tokens"),
        )),
    );
    set(
        GEN_AI_USAGE_INPUT_COST,
        usage("input_cost_usd", None).cloned(),
    );
    set(
        GEN_AI_USAGE_OUTPUT_COST,
        usage("output_cost_usd", None).cloned(),
    );

    set("atif.step_id", step.get("step_id").cloned());
    // More than one: the step's usage covers several calls.
    set("atif.llm_call_count", step.get("llm_call_count").cloned());
    set(
        SOURCE_SPAN_ID,
        reader::text(lmnr, "span_id").map(Value::from),
    );
    (model, attributes)
}

fn split_model(name: Option<&str>) -> (Option<&str>, Option<&str>) {
    match name.and_then(|name| name.split_once('/')) {
        Some((provider, model)) => (Some(provider), Some(model)),
        None => (None, name),
    }
}

/// Some producers write token counts as floats.
fn whole_number(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|number| number as i64))
        .filter(|number| *number >= 0)
}

fn is_empty(value: &Value) -> bool {
    value.as_str() == Some("") || value.as_array().is_some_and(Vec::is_empty)
}

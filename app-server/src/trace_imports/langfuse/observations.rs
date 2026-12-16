//! A Langfuse trace's observations -> one imported trace, built the way the
//! Python SDK's Langfuse bridge translates the spans the Langfuse SDK exports
//! (`bridges/langfuse/processor.py`): span id = the observation id
//! ([`span_id_of`]), trace id = the `traceId` ([`trace_id_of`]), so a trace
//! imported after it was recorded live through the bridge gets the same ids.

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use serde_json::{Map, Value, json};

use super::translate::{
    first_string, genai_input, genai_output, is_llm, is_semconv, metadata_value, parse_json,
    span_type, split_langchain_tools, tags, usage_attributes,
};
use crate::trace_imports::{
    attributes::{
        ASSOCIATION_SESSION_ID, ASSOCIATION_TAGS, ASSOCIATION_USER_ID, GEN_AI_INPUT_MESSAGES,
        GEN_AI_OUTPUT_MESSAGES, GEN_AI_REQUEST_MODEL, GEN_AI_RESPONSE_MODEL, GEN_AI_SYSTEM,
        GEN_AI_TOOL_DEFINITIONS, SPAN_BRIDGE_NAME, SPAN_INPUT, SPAN_OUTPUT, SPAN_TYPE, json_text,
        model_parameter_attributes, provider_name,
    },
    ids::{span_id_of, trace_id_of},
    messages::{normalize_messages, truthy},
    trace::{ImportedEvent, ImportedSpan, ImportedTrace},
};

/// An observation as `GET /api/public/v2/observations` returns it.
pub type Observation = Map<String, Value>;

const BRIDGE_NAME: &str = "langfuse";
/// The `langfuse.*` attributes the Langfuse SDK sets and the bridge keeps
/// next to the converted ones.
const LF_OBSERVATION_TYPE: &str = "langfuse.observation.type";
const LF_OBSERVATION_LEVEL: &str = "langfuse.observation.level";
const LF_OBSERVATION_STATUS_MESSAGE: &str = "langfuse.observation.status_message";
const LF_OBSERVATION_METADATA: &str = "langfuse.observation.metadata";
const LF_OBSERVATION_MODEL_PARAMETERS: &str = "langfuse.observation.model.parameters";
const LF_OBSERVATION_COMPLETION_START_TIME: &str = "langfuse.observation.completion_start_time";
const LF_OBSERVATION_PROMPT_NAME: &str = "langfuse.observation.prompt.name";
const LF_OBSERVATION_PROMPT_VERSION: &str = "langfuse.observation.prompt.version";
const LF_ENVIRONMENT: &str = "langfuse.environment";
const LF_RELEASE: &str = "langfuse.release";
const LF_VERSION: &str = "langfuse.version";
/// An observation that had not ended when it was imported; it ends where it
/// started.
const LF_OBSERVATION_INCOMPLETE: &str = "langfuse.observation.incomplete";

/// Metadata keys Langfuse's server reads as the trace's session, user and
/// tags (`langfuse.openai` documents them). They are not repeated as Laminar
/// metadata.
const METADATA_SESSION_ID: &str = "langfuse_session_id";
const METADATA_USER_ID: &str = "langfuse_user_id";
const METADATA_TAGS: &str = "langfuse_tags";
/// Metadata Langfuse's server adds from the OTel resource and scope, which
/// Laminar doesn't keep for live spans either.
const SERVER_METADATA_PREFIXES: [&str; 2] = ["resourceAttributes.", "scope."];
/// The OTel attributes Langfuse's server didn't map, kept in metadata.
const UNMAPPED_ATTRIBUTES_PREFIX: &str = "attributes.";
/// The root Langfuse's v4 backfill gives each trace ingested before the
/// cutover, holding the trace's name, input, output and metadata. The
/// trace's top-level observations are its children.
const VIRTUAL_ROOT_PREFIX: &str = "t-";

static NULL: Value = Value::Null;

fn field<'a>(observation: &'a Observation, key: &str) -> &'a Value {
    observation.get(key).unwrap_or(&NULL)
}

fn text<'a>(observation: &'a Observation, key: &str) -> Option<&'a str> {
    observation
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

pub fn observation_id(observation: &Observation) -> Option<&str> {
    text(observation, "id")
}

pub fn trace_id(observation: &Observation) -> Option<&str> {
    text(observation, "traceId")
}

fn parse_time(observation: &Observation, key: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text(observation, key)?)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// The trace's spans. A parent the trace doesn't hold (an app root under
/// another service's span) is dropped, so the span becomes a root.
pub fn build_trace(source_trace_id: &str, observations: Vec<Observation>) -> ImportedTrace {
    let mut seen: HashSet<String> = HashSet::new();
    let observations: Vec<Observation> = observations
        .into_iter()
        .filter(|observation| {
            observation_id(observation).is_some_and(|id| seen.insert(id.to_string()))
        })
        .collect();
    let virtual_root = format!("{VIRTUAL_ROOT_PREFIX}{source_trace_id}");
    let has_virtual_root = seen.contains(&virtual_root);
    let mut spans: Vec<ImportedSpan> = observations
        .iter()
        .map(|observation| {
            let id = observation_id(observation).unwrap_or_default();
            let parent = text(observation, "parentObservationId")
                .filter(|parent| *parent != id && seen.contains(*parent))
                .or((has_virtual_root && id != virtual_root).then_some(virtual_root.as_str()));
            // Langfuse's server treats a span as the trace root (whose
            // metadata is the trace's) when it has no parent or is marked so.
            let is_root =
                parent.is_none() || field(observation, "isRootObservation") == &json!(true);
            build_span(observation, parent, is_root)
        })
        .collect();
    if has_virtual_root {
        end_virtual_root(&mut spans, span_id_of(&virtual_root));
    }
    spans.sort_by_key(|span| span.start_time);
    ImportedTrace {
        trace_id: trace_id_of(source_trace_id),
        spans,
    }
}

/// Langfuse's backfill writes a migrated trace's `t-` root without an end
/// time. It isn't unfinished: it spans the trace, so it ends with the last
/// span.
fn end_virtual_root(spans: &mut [ImportedSpan], root_id: u64) {
    let Some(last_end) = spans
        .iter()
        .filter(|span| span.span_id != root_id)
        .map(|span| span.end_time)
        .max()
    else {
        return;
    };
    if let Some(root) = spans.iter_mut().find(|span| span.span_id == root_id)
        && root.attributes.remove(LF_OBSERVATION_INCOMPLETE).is_some()
    {
        root.end_time = last_end.max(root.start_time);
    }
}

fn build_span(observation: &Observation, parent: Option<&str>, is_root: bool) -> ImportedSpan {
    let observation_type = text(observation, "type").unwrap_or("SPAN");
    let llm = is_llm(observation_type);
    let metadata: Map<String, Value> = field(observation, "metadata")
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| {
            !SERVER_METADATA_PREFIXES
                .iter()
                .any(|prefix| key.starts_with(prefix))
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();

    let mut attributes = Map::new();
    if let Some(span_type) = span_type(observation_type) {
        attributes.insert(SPAN_TYPE.to_string(), json!(span_type));
    }
    attributes.insert(SPAN_BRIDGE_NAME.to_string(), json!(BRIDGE_NAME));
    attributes.insert(
        LF_OBSERVATION_TYPE.to_string(),
        json!(observation_type.to_lowercase()),
    );

    if let Some(model) = text(observation, "model") {
        attributes.insert(GEN_AI_REQUEST_MODEL.to_string(), json!(model));
        attributes.insert(GEN_AI_RESPONSE_MODEL.to_string(), json!(model));
    }
    if let Some(provider) = provider(&metadata) {
        attributes.insert(GEN_AI_SYSTEM.to_string(), json!(provider));
    }
    if let Value::Object(params) = parse_json(field(observation, "modelParameters")) {
        let (mapped, rest) = model_parameter_attributes(&params);
        attributes.extend(mapped);
        // Only the parameters that have no request attribute stay.
        if !rest.is_empty() {
            attributes.insert(
                LF_OBSERVATION_MODEL_PARAMETERS.to_string(),
                json_text(&Value::Object(rest)),
            );
        }
    }
    attributes.extend(usage_attributes(
        field(observation, "usageDetails"),
        field(observation, "costDetails"),
    ));
    attributes.extend(input_attributes(llm, field(observation, "input")));
    attributes.extend(output_attributes(llm, field(observation, "output")));
    attributes.extend(association_attributes(observation, &metadata, is_root));

    for (attribute, key) in [
        (LF_OBSERVATION_STATUS_MESSAGE, "statusMessage"),
        (LF_OBSERVATION_PROMPT_NAME, "promptName"),
        (LF_OBSERVATION_COMPLETION_START_TIME, "completionStartTime"),
        (LF_RELEASE, "release"),
        (LF_VERSION, "version"),
    ] {
        if let Some(value) = text(observation, key) {
            attributes.insert(attribute.to_string(), json!(value));
        }
    }
    if let Some(version) = observation.get("promptVersion").filter(|v| v.is_number()) {
        attributes.insert(LF_OBSERVATION_PROMPT_VERSION.to_string(), version.clone());
    }
    let level = text(observation, "level").unwrap_or("DEFAULT");
    if level != "DEFAULT" {
        attributes.insert(LF_OBSERVATION_LEVEL.to_string(), json!(level));
    }
    if let Some(environment) = text(observation, "environment").filter(|env| *env != "default") {
        attributes.insert(LF_ENVIRONMENT.to_string(), json!(environment));
    }

    let start_time = parse_time(observation, "startTime").unwrap_or_default();
    let end_time = match parse_time(observation, "endTime") {
        Some(end_time) => end_time.max(start_time),
        None => {
            attributes.insert(LF_OBSERVATION_INCOMPLETE.to_string(), json!(true));
            start_time
        }
    };
    // Laminar marks a span failed by its `exception` event; Langfuse records
    // a failure (or an OTel ERROR status) as level ERROR.
    let events = if level == "ERROR" {
        vec![ImportedEvent {
            name: "exception".to_string(),
            time: end_time,
            attributes: Map::from_iter([
                ("exception.type".to_string(), json!("Error")),
                (
                    "exception.message".to_string(),
                    json!(text(observation, "statusMessage").unwrap_or_default()),
                ),
            ]),
        }]
    } else {
        Vec::new()
    };

    let observation_id = observation_id(observation).unwrap_or_default();
    ImportedSpan {
        span_id: span_id_of(observation_id),
        parent_span_id: parent.map(span_id_of),
        name: text(observation, "name")
            .map(str::to_string)
            .unwrap_or(observation_type.to_lowercase()),
        start_time,
        end_time,
        attributes,
        events,
    }
}

/// LangChain's `ls_provider` metadata, as Laminar's model prices name the
/// provider, else the provider an OTel instrumentation recorded (kept by
/// Langfuse's server among the unmapped attributes). `langfuse.openai`
/// records none: the client may point at any OpenAI-compatible API.
fn provider(metadata: &Map<String, Value>) -> Option<String> {
    let recorded = |key: &str| {
        metadata
            .get(key)
            .and_then(Value::as_str)
            .filter(|provider| !provider.is_empty() && *provider != "Unknown")
    };
    if let Some(provider) = recorded("ls_provider") {
        return Some(provider_name(provider).to_string());
    }
    ["gen_ai.provider.name", "gen_ai.system", "llm.provider"]
        .iter()
        .find_map(|key| recorded(&format!("{UNMAPPED_ATTRIBUTES_PREFIX}{key}")))
        .map(str::to_string)
}

/// The raw value as `lmnr.span.input` / `output`: the API returns input and
/// output as the text the SDK sent.
fn raw_payload(value: &Value) -> Option<Value> {
    match value {
        Value::String(text) if !text.is_empty() => Some(value.clone()),
        Value::Null | Value::String(_) => None,
        other => Some(json_text(other)),
    }
}

/// An LLM input as GenAI messages and tool definitions, so the transcript
/// view renders it; anything else (or an unrecognized LLM shape) as the raw
/// `lmnr.span.input`.
fn input_attributes(llm: bool, input: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if llm && let Some((messages, tools)) = genai_input(input) {
        let (messages, langchain_tools) = split_langchain_tools(messages);
        let messages = if is_semconv(&messages) {
            messages
        } else {
            normalize_messages(&messages, false)
        };
        out.insert(
            GEN_AI_INPUT_MESSAGES.to_string(),
            json_text(&Value::Array(messages)),
        );
        let tools = tools
            .filter(truthy)
            .or((!langchain_tools.is_empty()).then(|| Value::Array(langchain_tools)));
        if let Some(tools) = tools {
            out.insert(GEN_AI_TOOL_DEFINITIONS.to_string(), json_text(&tools));
        }
        return out;
    }
    if let Some(raw) = raw_payload(input) {
        out.insert(SPAN_INPUT.to_string(), raw);
    }
    out
}

fn output_attributes(llm: bool, output: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    if llm && let Some(messages) = genai_output(output) {
        let messages = if is_semconv(&messages) {
            messages
        } else {
            normalize_messages(&messages, true)
        };
        out.insert(
            GEN_AI_OUTPUT_MESSAGES.to_string(),
            json_text(&Value::Array(messages)),
        );
        return out;
    }
    if let Some(raw) = raw_payload(output) {
        out.insert(SPAN_OUTPUT.to_string(), raw);
    }
    out
}

/// Session, user, tags and metadata, as Langfuse's server resolved them.
///
/// The API merges the trace's metadata into every observation's, so trace
/// metadata can't be told apart from an observation's own. The root's
/// metadata becomes Laminar trace metadata, as the bridge makes a root
/// span's (Langfuse treats it as the trace's); elsewhere it stays on the span
/// as `langfuse.observation.metadata`. Laminar applies association
/// properties to the whole trace, so the trace gets the same metadata.
fn association_attributes(
    observation: &Observation,
    metadata: &Map<String, Value>,
    is_root: bool,
) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(session_id) = first_string([
        observation.get("sessionId"),
        metadata.get(METADATA_SESSION_ID),
    ]) {
        out.insert(ASSOCIATION_SESSION_ID.to_string(), json!(session_id));
    }
    if let Some(user_id) = first_string([observation.get("userId"), metadata.get(METADATA_USER_ID)])
    {
        out.insert(ASSOCIATION_USER_ID.to_string(), json!(user_id));
    }
    if let Some(tags) = [observation.get("tags"), metadata.get(METADATA_TAGS)]
        .into_iter()
        .flatten()
        .find_map(tags)
    {
        out.insert(ASSOCIATION_TAGS.to_string(), json!(tags));
    }

    let mut rest = Map::new();
    for (key, value) in metadata {
        if [METADATA_SESSION_ID, METADATA_USER_ID, METADATA_TAGS].contains(&key.as_str()) {
            continue;
        }
        if is_root && !key.starts_with(UNMAPPED_ATTRIBUTES_PREFIX) {
            if let Some(value) = metadata_value(value) {
                out.insert(format!("lmnr.association.properties.metadata.{key}"), value);
            }
        } else {
            rest.insert(key.clone(), value.clone());
        }
    }
    if !rest.is_empty() {
        out.insert(
            LF_OBSERVATION_METADATA.to_string(),
            json_text(&Value::Object(rest)),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use super::*;

    /// Equal as the ingested values compare: JSON text by its parsed value
    /// (the Python SDK's `json_dumps` spaces it differently), numbers by value
    /// (summed costs may differ in the last digit).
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
            (Value::Number(a), Value::Number(b)) => {
                let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
            }
            _ => a == b,
        }
    }

    fn hex_id(value: &Value) -> Option<u64> {
        value
            .as_str()
            .map(|id| u64::from_str_radix(id, 16).unwrap())
    }

    fn observations(value: Value) -> Vec<Observation> {
        serde_json::from_value(value).unwrap()
    }

    const TRACE: &str = "b969528402e702490b39b959a3686ae2";

    #[test]
    fn parents_outside_the_trace_are_dropped_and_v3_roots_adopt_orphans() {
        let at = "2026-12-02T10:00:00.000Z";
        // An app root under another service's span.
        let trace = build_trace(
            TRACE,
            observations(json!([
                {"id": "000000000000000a", "traceId": TRACE, "parentObservationId": "00000000000000ff",
                 "isRootObservation": true, "type": "SPAN", "startTime": at, "endTime": at},
                {"id": "000000000000000b", "traceId": TRACE, "parentObservationId": "000000000000000a",
                 "type": "SPAN", "startTime": at, "endTime": at},
            ])),
        );
        assert_eq!(trace.spans[0].parent_span_id, None);
        assert_eq!(trace.spans[1].parent_span_id, Some(0xa));

        // A migrated v3 trace: its trace-level copy becomes the root.
        let virtual_root = format!("t-{TRACE}");
        let trace = build_trace(
            TRACE,
            observations(json!([
                {"id": virtual_root, "traceId": TRACE, "type": "SPAN", "name": "trace", "startTime": at, "endTime": null},
                {"id": "000000000000000a", "traceId": TRACE, "type": "GENERATION", "startTime": at,
                 "endTime": "2026-12-02T10:00:03.000Z"},
            ])),
        );
        let root = span_id_of(&virtual_root);
        assert_eq!(trace.spans[0].span_id, root);
        assert_eq!(trace.spans[0].parent_span_id, None);
        assert_eq!(trace.spans[1].parent_span_id, Some(root));
        // It has no end time of its own; it ends with the trace.
        assert_eq!(trace.spans[0].end_time, trace.spans[1].end_time);
        assert!(
            !trace.spans[0]
                .attributes
                .contains_key(LF_OBSERVATION_INCOMPLETE)
        );
    }

    #[test]
    fn spans_keep_what_laminar_has_no_field_for() {
        let trace = build_trace(
            TRACE,
            observations(json!([
                {"id": "000000000000000a", "traceId": TRACE, "type": "SPAN", "name": "root",
                 "startTime": "2026-12-02T10:00:00.000Z", "endTime": "2026-12-02T10:00:02.000Z",
                 "metadata": {"team": "a", "attributes.custom": "x", "scope.name": "langfuse-sdk",
                              "resourceAttributes.service.name": "svc", "langfuse_user_id": "u"}},
                {"id": "000000000000000b", "traceId": TRACE, "parentObservationId": "000000000000000a",
                 "type": "GENERATION", "name": "call", "level": "ERROR", "statusMessage": "overloaded",
                 "environment": "prod", "model": "claude-sonnet-4", "startTime": "2026-12-02T10:00:01.000Z",
                 "modelParameters": {"temperature": 0.1, "user": "u"},
                 "input": "[{\"role\": \"user\", \"parts\": [{\"type\": \"text\", \"content\": \"yo\"}]}]",
                 "metadata": {"team": "a", "attributes.gen_ai.system": "anthropic"}},
            ])),
        );
        let root = &trace.spans[0].attributes;
        assert_eq!(
            root["lmnr.association.properties.metadata.team"],
            json!("a")
        );
        assert_eq!(root[ASSOCIATION_USER_ID], json!("u"));
        assert_eq!(
            root[LF_OBSERVATION_METADATA],
            json!(r#"{"attributes.custom":"x"}"#)
        );
        assert!(!root.contains_key(SPAN_TYPE));

        let call = &trace.spans[1];
        assert_eq!(call.attributes[SPAN_TYPE], json!("LLM"));
        assert_eq!(call.attributes[GEN_AI_SYSTEM], json!("anthropic"));
        assert_eq!(call.attributes["gen_ai.request.temperature"], json!(0.1));
        assert_eq!(
            call.attributes[LF_OBSERVATION_MODEL_PARAMETERS],
            json!(r#"{"user":"u"}"#)
        );
        assert_eq!(call.attributes[LF_ENVIRONMENT], json!("prod"));
        assert_eq!(call.attributes[LF_OBSERVATION_LEVEL], json!("ERROR"));
        // Semconv messages pass through, as ingestion reads them.
        assert_eq!(
            call.attributes[GEN_AI_INPUT_MESSAGES],
            json!(r#"[{"role":"user","parts":[{"type":"text","content":"yo"}]}]"#)
        );
        assert_eq!(
            call.attributes[LF_OBSERVATION_METADATA],
            json!(r#"{"team":"a","attributes.gen_ai.system":"anthropic"}"#)
        );
        // Unfinished: it ends where it started.
        assert_eq!(call.end_time, call.start_time);
        assert_eq!(call.attributes[LF_OBSERVATION_INCOMPLETE], json!(true));
        assert_eq!(call.events[0].name, "exception");
        assert_eq!(
            call.events[0].attributes["exception.message"],
            json!("overloaded")
        );
    }

    const COMPARED_PREFIXES: [&str; 3] = ["lmnr.", "gen_ai.", "llm."];
    const ASSOCIATION_PREFIX: &str = "lmnr.association.properties.";
    /// Langfuse's server prices every generation it has a model price for;
    /// the live bridge only sees costs the SDK reported.
    const COST_ATTRIBUTES: [&str; 3] = [
        "gen_ai.usage.input_cost",
        "gen_ai.usage.output_cost",
        "gen_ai.usage.cost",
    ];

    fn compared(key: &str) -> bool {
        COMPARED_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix))
    }

    /// Every recorded scenario, read back from a real Langfuse's v2 API,
    /// imports into the spans the live bridge builds from what the SDK
    /// exported. Association properties (session, user, tags, metadata) are
    /// compared per trace: Laminar applies them to the whole trace, and the
    /// API can't tell trace metadata from an observation's own.
    #[test]
    fn imports_match_the_python_bridge() {
        let fixtures: Map<String, Value> =
            serde_json::from_str(include_str!("testdata/bridge_parity.json")).unwrap();
        for (scenario, fixture) in fixtures {
            let mut by_trace: HashMap<String, Vec<Observation>> = HashMap::new();
            for observation in fixture["observations"].as_array().unwrap() {
                let observation = observation.as_object().unwrap().clone();
                let trace = trace_id(&observation).unwrap().to_string();
                by_trace.entry(trace).or_default().push(observation);
            }
            let traces: Vec<ImportedTrace> = by_trace
                .into_iter()
                .map(|(trace, observations)| build_trace(&trace, observations))
                .collect();
            let expected = fixture["spans"].as_array().unwrap();
            let span_count: usize = traces.iter().map(|trace| trace.spans.len()).sum();
            assert_eq!(span_count, expected.len(), "{scenario}: span count");

            let mut got_association: BTreeMap<(String, String), Value> = BTreeMap::new();
            let mut want_association: BTreeMap<(String, String), Value> = BTreeMap::new();
            for want in expected {
                let span_id = hex_id(&want["span_id"]).unwrap();
                let (trace, got) = traces
                    .iter()
                    .flat_map(|trace| trace.spans.iter().map(move |span| (trace, span)))
                    .find(|(_, span)| span.span_id == span_id)
                    .unwrap_or_else(|| panic!("{scenario}: no span {}", want["name"]));
                let context = format!("{scenario}/{}", got.name);
                let trace_hex = format!("{:032x}", trace.trace_id.as_u128());
                assert_eq!(trace_hex, want["trace_id"].as_str().unwrap(), "{context}");
                assert_eq!(json!(got.name), want["name"], "{context}");
                assert_eq!(
                    got.parent_span_id,
                    hex_id(&want["parent_span_id"]),
                    "{context}"
                );
                // The API returns milliseconds.
                for (time, key) in [
                    (got.start_time, "start_time_unix_nano"),
                    (got.end_time, "end_time_unix_nano"),
                ] {
                    let want_nanos = want[key].as_i64().unwrap();
                    let got_nanos = time.timestamp_nanos_opt().unwrap();
                    assert!(
                        (got_nanos - want_nanos).abs() < 1_000_000,
                        "{context}: {key} {got_nanos} vs {want_nanos}"
                    );
                }

                let want_attributes = want["attributes"].as_object().unwrap();
                for (attributes, association) in [
                    (&got.attributes, &mut got_association),
                    (want_attributes, &mut want_association),
                ] {
                    for (key, value) in attributes {
                        if key.starts_with(ASSOCIATION_PREFIX) {
                            association.insert((trace_hex.clone(), key.clone()), value.clone());
                        }
                    }
                }
                let mut keys: Vec<&String> = got
                    .attributes
                    .keys()
                    .chain(want_attributes.keys())
                    .filter(|key| compared(key) && !key.starts_with(ASSOCIATION_PREFIX))
                    .filter(|key| {
                        !COST_ATTRIBUTES.contains(&key.as_str())
                            || want_attributes.contains_key(*key)
                    })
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
            for (key, want) in &want_association {
                let got = got_association.get(key).unwrap_or(&Value::Null);
                assert!(
                    same(got, want),
                    "{scenario}: {key:?}\n  import: {got}\n  bridge: {want}"
                );
            }
            for key in got_association.keys() {
                assert!(
                    want_association.contains_key(key),
                    "{scenario}: import has {key:?} = {}",
                    got_association[key]
                );
            }
        }
    }
}

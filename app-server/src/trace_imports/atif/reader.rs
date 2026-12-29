//! Reads ATIF v1 documents and their lmnr-atif fields (`extra.lmnr`). A port of
//! the SDKs' `trajectory/reader.py` / `reader.ts`; the spec is
//! `spec/lmnr-atif/lmnr-atif.md` in lmnr-python (§ references below). Keep the
//! three in step.
//!
//! Works on the raw JSON, so a field of an unexpected type reads as absent
//! instead of failing the document. Every helper takes the trajectory's
//! [`Extension`], `None` for plain ATIF.

use std::ops::Range;

use serde_json::{Map, Value};

/// The lmnr-atif `major.minor` this reads. While the major is 0, a different
/// minor is a breaking change (§2).
const SPEC_VERSION: (u64, u64) = (0, 1);
pub const SPEC_VERSION_TEXT: &str = "0.1.2";
/// In a trajectory's lmnr-atif fields: they were filled from ATIF v2's core
/// fields ([`super::v2`]), so no Laminar SDK wrote the file.
pub const CORE_ONLY: &str = "core_only";
/// On an embedded trajectory: it goes on from its parent's history, up to the
/// step with this `step_id`. Only [`super::v2`] writes it.
pub const INHERITS_BEFORE_STEP: &str = "inherits_before_step";
/// On an agent step whose reasoning, text and tool calls don't come in that
/// order: all of them as the model gave them, a call as `{type: "tool_call",
/// tool_call_id}`. Only [`super::v2`] writes it.
pub const ORDERED_CONTENT: &str = "ordered_content";
/// On a tool call that called a model itself: that call, with the fields of an
/// agent step. Only [`super::v2`] writes it.
pub const LLM_CALL: &str = "llm_call";
/// The oldest ATIF minor the extension can live in.
const MIN_ATIF_MINOR: u64 = 7;

/// `value[key]` when it is an array, else empty.
pub fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// `value[key]` when it is a non-empty string.
pub fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

fn semver(version: &str) -> Option<(u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    match (parts.next()?, parts.next()?, parts.next()?, parts.next()) {
        (Some(major), Some(minor), Some(_), None) => Some((major, minor)),
        _ => None,
    }
}

/// The minor of an `ATIF-v1.<minor>` version.
pub fn atif_v1_minor(schema_version: &str) -> Option<u64> {
    schema_version.strip_prefix("ATIF-v1.")?.parse().ok()
}

/// `value.extra.lmnr`, whether or not it can be trusted.
fn lmnr_extra(value: &Value) -> Option<&Value> {
    value
        .get("extra")?
        .get("lmnr")
        .filter(|fields| fields.is_object())
}

/// The lmnr-atif fields of one trajectory document.
#[derive(Clone, Copy)]
pub struct Extension<'a> {
    fields: &'a Value,
    parent: Option<&'a Extension<'a>>,
}

impl<'a> Extension<'a> {
    /// `None` for plain ATIF, including an incompatible spec version. An
    /// embedded subagent inherits its parent's version, and resolves `$ref`s
    /// against the parent's `defs` when its own don't have the key (§6.6).
    pub fn read(trajectory: &'a Value, parent: Option<&'a Extension<'a>>) -> Option<Self> {
        let fields = lmnr_extra(trajectory);
        let compatible = match fields.and_then(|fields| fields.get("spec_version")) {
            Some(version) => version.as_str().and_then(semver) == Some(SPEC_VERSION),
            None => parent.is_some(),
        };
        let atif_ok = match trajectory.get("schema_version") {
            None | Some(Value::Null) => true,
            Some(version) => version.as_str().is_some_and(|version| {
                version.starts_with("ATIF-v2.")
                    || atif_v1_minor(version).is_some_and(|minor| minor >= MIN_ATIF_MINOR)
            }),
        };
        (compatible && atif_ok).then_some(Self {
            fields: fields.unwrap_or(&Value::Null),
            parent,
        })
    }

    pub fn fields(&self) -> &'a Value {
        self.fields
    }

    pub fn is_core_only(&self) -> bool {
        self.fields.get(CORE_ONLY) == Some(&Value::Bool(true))
    }

    /// A step's `extra.lmnr.<key>` override, following a `{"$ref": key}` into
    /// `defs.<kind>`. `None` when absent or when the ref doesn't resolve.
    fn over(&self, step: &'a Value, key: &str, kind: &str) -> Option<&'a Value> {
        let value = lmnr_extra(step)?.get(key).filter(|v| !v.is_null())?;
        let Some(reference) = value.get("$ref") else {
            return Some(value);
        };
        let reference = reference.as_str()?;
        let mut extension = Some(self);
        while let Some(current) = extension {
            let defs = current.fields.get("defs").and_then(|defs| defs.get(kind));
            if let Some(found) = defs.and_then(|defs| defs.get(reference)) {
                return Some(found);
            }
            extension = current.parent;
        }
        None
    }
}

/// `value.extra.lmnr`, only when the trajectory's extension is readable.
/// `Null` otherwise, which every lookup reads as absent.
pub fn fields<'a>(value: &'a Value, ext: Option<&Extension>) -> &'a Value {
    ext.and_then(|_| lmnr_extra(value)).unwrap_or(&Value::Null)
}

pub fn source(step: &Value) -> &str {
    step.get("source").and_then(Value::as_str).unwrap_or("user")
}

/// `system` steps before the first `user` or `agent` step: the system prompt
/// (§6.3). One that changes the context is part of the history instead.
pub fn leading_system_count(steps: &[Value]) -> usize {
    steps
        .iter()
        .take_while(|step| {
            source(step) == "system" && step.pointer("/extra/context_management").is_none()
        })
        .count()
}

/// The turns a trajectory marks (§6.9), as the steps of each. Empty when it marks
/// none: it is one trace then.
pub fn turns<'a>(trajectory: &'a Value, ext: Option<&Extension>) -> Vec<Turn<'a>> {
    let steps = list(trajectory, "steps");
    let mut turns: Vec<Turn> = Vec::new();
    for (index, step) in steps.iter().enumerate() {
        if source(step) == "agent" {
            continue;
        }
        let Some(id) = text(fields(step, ext), "turn_id") else {
            continue;
        };
        // The steps before the first turn belong to it.
        let start = turns.last_mut().map_or(0, |previous| {
            previous.steps.end = index;
            index
        });
        turns.push(Turn {
            id,
            steps: start..steps.len(),
        });
    }
    turns
}

pub struct Turn<'a> {
    pub id: &'a str,
    pub steps: Range<usize>,
}

pub fn results(step: &Value) -> &[Value] {
    step.get("observation")
        .map(|observation| list(observation, "results"))
        .unwrap_or_default()
}

/// The call's own system prompt, when it isn't the trajectory's (§6.3). An
/// empty one means the call had none.
pub fn system_prompt_override<'a>(
    step: &'a Value,
    ext: Option<&Extension<'a>>,
) -> Option<&'a Value> {
    ext?.over(step, "system_prompt", "system_prompts")
}

/// The exact conversation the call received, when it isn't the history before
/// it (§6.4).
pub fn input_messages_override<'a>(
    step: &'a Value,
    ext: Option<&Extension<'a>>,
) -> Option<&'a Vec<Value>> {
    ext?.over(step, "input_messages", "input_messages")?
        .as_array()
}

/// Tools offered to an agent step (§6.5).
pub fn tool_definitions<'a>(
    trajectory: &'a Value,
    step: &'a Value,
    ext: Option<&Extension<'a>>,
) -> Option<&'a Vec<Value>> {
    ext.and_then(|ext| ext.over(step, "tool_definitions", "tool_definitions"))
        .and_then(Value::as_array)
        .or_else(|| trajectory.get("agent")?.get("tool_definitions")?.as_array())
        .filter(|tools| !tools.is_empty())
}

pub struct RecordedError<'a> {
    pub kind: &'a str,
    pub message: &'a str,
    pub stacktrace: &'a str,
}

fn recorded_error(fields: &Value) -> RecordedError<'_> {
    let error = fields.get("error").unwrap_or(&Value::Null);
    RecordedError {
        kind: text(error, "type").unwrap_or("Error"),
        message: text(error, "message").unwrap_or_default(),
        stacktrace: text(error, "stacktrace").unwrap_or_default(),
    }
}

/// Why the step's LLM call failed, if it did.
pub fn step_error<'a>(step: &'a Value, ext: Option<&Extension>) -> Option<RecordedError<'a>> {
    let fields = fields(step, ext);
    (text(fields, "status") == Some("error")).then(|| recorded_error(fields))
}

/// Why the tool call failed, if it did. Also reads the flags Harbor's own
/// agents write (§7).
pub fn result_error<'a>(result: &'a Value, ext: Option<&Extension>) -> Option<RecordedError<'a>> {
    let fields = fields(result, ext);
    match text(fields, "status") {
        Some("error") => return Some(recorded_error(fields)),
        Some("ok") => return None,
        _ => {}
    }
    let extra = result.get("extra")?;
    ["tool_result_is_error", "is_error"]
        .iter()
        .any(|key| extra.get(key) == Some(&Value::Bool(true)))
        .then_some(RecordedError {
            kind: "ToolError",
            message: "",
            stacktrace: "",
        })
}

/// Usage without an ATIF core field (§4.7): the lmnr-atif key, else the bare
/// one other producers write.
pub fn usage<'a>(
    metrics: &'a Value,
    ext: Option<&Extension>,
    key: &str,
    bare_key: Option<&str>,
) -> Option<&'a Value> {
    fields(metrics, ext)
        .get(key)
        .filter(|value| value.is_number())
        .or_else(|| {
            metrics
                .get("extra")?
                .get(bare_key?)
                .filter(|value| value.is_number())
        })
}

/// Whether the step's observation replaces everything before it. ATIF v1.7
/// §VII: only a system step can.
pub fn replaces_context(step: &Value) -> bool {
    source(step) == "system"
        && step
            .pointer("/extra/context_management/boundary")
            .and_then(Value::as_str)
            == Some("replace")
}

pub fn as_object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object().filter(|map| !map.is_empty())
}

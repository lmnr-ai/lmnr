//! What an uploaded ATIF document is: whether we can read it, and which
//! trajectory it is.

use serde_json::Value;
use uuid::Uuid;

use super::reader::{self, Extension};
use crate::traces::dedup::content_hash;

const MAX_ID_BYTES: usize = 256;

/// Why a document can't be converted, for the uploader. Never quotes content.
pub fn validate(document: &Value) -> Result<(), String> {
    if is_v2(document) {
        return Err(
            "ATIF v2 is not supported yet; convert it with `atif convert <file> --to atif@1.8`"
                .to_string(),
        );
    }
    if !document.is_object() {
        return Err("the trajectory must be a JSON object".to_string());
    }
    match document.get("schema_version") {
        // Harbor's own model defaults a missing version.
        None | Some(Value::Null) => {}
        Some(version) => {
            if version.as_str().and_then(reader::atif_v1_minor).is_none() {
                return Err("schema_version must be ATIF-v1.x".to_string());
            }
        }
    }
    validate_steps(document)
}

/// A v2 file is NDJSON, so it may arrive as its text, as an array of its
/// records, or as its first record alone. That one is a `meta` record with the
/// version, or an `event` in a stream without a header.
fn is_v2(document: &Value) -> bool {
    let starts_v2 = |record: &Value| {
        matches!(reader::text(record, "type"), Some("meta" | "event"))
            && record.get("steps").is_none()
    };
    match document {
        Value::String(text) => text
            .lines()
            .next()
            .and_then(|line| serde_json::from_str(line).ok())
            .is_some_and(|record| starts_v2(&record)),
        Value::Array(records) => records.first().is_some_and(starts_v2),
        _ => {
            starts_v2(document)
                || reader::text(document, "schema_version")
                    .is_some_and(|version| version.starts_with("ATIF-v2"))
        }
    }
}

fn validate_steps(document: &Value) -> Result<(), String> {
    let steps = document
        .get("steps")
        .and_then(Value::as_array)
        .ok_or("steps must be an array")?;
    if steps.is_empty() {
        return Err("the trajectory has no steps".to_string());
    }
    for (index, step) in steps.iter().enumerate() {
        let source = step.get("source").and_then(Value::as_str);
        if !matches!(source, Some("system" | "user" | "agent")) {
            return Err(format!(
                "steps[{index}].source must be system, user or agent"
            ));
        }
    }
    Ok(())
}

/// Which trajectory this is, within a project: its `trajectory_id`, else its
/// content. `session_id` can't tell: ATIF lets continuations and sibling runs
/// share one, and several Harbor agents write a constant (`"unknown"`), so
/// distinct runs would be taken for copies.
pub fn identity(document: &Value) -> String {
    let hashed = |value: &Value| format!("blake3:{}", hex::encode(content_hash(value)));
    match document.get("trajectory_id") {
        Some(Value::String(id)) if !id.is_empty() => {
            // It is an indexed Postgres value: bounded, and without NULs.
            if id.len() <= MAX_ID_BYTES && !id.contains('\0') {
                id.clone()
            } else {
                hashed(&Value::String(id.clone()))
            }
        }
        _ => hashed(document),
    }
}

/// The trace a trajectory is stored as. Never one of the trajectory's own
/// `trace_ids`, which a live trace may hold.
pub fn trace_id(project_id: Uuid, identity: &str) -> Uuid {
    Uuid::new_v5(&project_id, format!("atif:{identity}").as_bytes())
}

/// The traces the trajectory was written from, when the SDK that wrote it also
/// exported them to Laminar (lmnr-atif `exported`).
pub fn exported_trace_ids(document: &Value) -> Vec<Uuid> {
    let Some(ext) = Extension::read(document, None) else {
        return Vec::new();
    };
    if ext.fields().get("exported") != Some(&Value::Bool(true)) {
        return Vec::new();
    }
    reader::list(ext.fields(), "trace_ids")
        .iter()
        .filter_map(|id| Uuid::parse_str(id.as_str()?).ok())
        .collect()
}

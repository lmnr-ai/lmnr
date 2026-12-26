//! What an uploaded ATIF document is: whether we can read it, and which
//! trajectory it is.

use serde_json::Value;
use uuid::Uuid;

use super::{
    reader::{self, Extension},
    v2,
};
use crate::traces::dedup::content_hash;

const MAX_ID_BYTES: usize = 256;

/// A trajectory to store, in the v1 shape.
pub struct Document {
    pub trajectory: Value,
    pub identity: String,
}

/// The trajectories of an uploaded document: a v1 trajectory as JSON, the
/// records of a v2 file as an array, or either file's text. Only a v2 file can
/// hold several. Errors are for the uploader and never quote content.
pub fn read(document: Value) -> Result<Vec<Document>, String> {
    let document = match document {
        Value::String(text) => parse_text(&text)?,
        document => document,
    };
    match document {
        Value::Array(records) if records.first().is_some_and(v2::is_first_record) => {
            let documents = v2::read(records)?.into_iter().map(|root| Document {
                identity: root
                    .content_id
                    .unwrap_or_else(|| identity(&root.trajectory)),
                trajectory: root.trajectory,
            });
            Ok(documents.collect())
        }
        document if is_v2_object(&document) => {
            Err("an ATIF v2 file is NDJSON: send its text, or an array of its records".to_string())
        }
        document => Ok(vec![Document {
            identity: identity(&document),
            trajectory: document,
        }]),
    }
}

/// Told apart by content as the v2 spec asks (`v1-migration.md`), never by a
/// file name.
fn parse_text(text: &str) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let first_line = text.lines().next().unwrap_or_default();
    match serde_json::from_str(first_line) {
        Ok(record) if v2::is_first_record(&record) => v2::parse_lines(text).map(Value::Array),
        Ok(document) if first_line.len() == text.len() => Ok(document),
        _ => serde_json::from_str(text)
            .map_err(|_| "the text is not an ATIF trajectory file".to_string()),
    }
}

/// A single record of a v2 file, or something that only claims to be v2.
fn is_v2_object(document: &Value) -> bool {
    v2::is_first_record(document)
        || reader::text(document, "schema_version")
            .is_some_and(|version| version.starts_with("ATIF-v2"))
}

/// Why a trajectory in the v1 shape can't be converted.
pub fn validate(trajectory: &Value) -> Result<(), String> {
    if !trajectory.is_object() {
        return Err("the trajectory must be a JSON object".to_string());
    }
    match trajectory.get("schema_version") {
        // Harbor's own model defaults a missing version.
        None | Some(Value::Null) => {}
        Some(version) => {
            let is_known = version.as_str().is_some_and(|version| {
                version.starts_with("ATIF-v2.") || reader::atif_v1_minor(version).is_some()
            });
            if !is_known {
                return Err("schema_version must be ATIF-v1.x or ATIF-v2.x".to_string());
            }
        }
    }
    validate_steps(trajectory)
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
fn identity(document: &Value) -> String {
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

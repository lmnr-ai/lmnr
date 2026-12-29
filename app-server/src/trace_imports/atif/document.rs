//! What an uploaded ATIF document is: whether we can read it, and which
//! trajectory it is.

use std::collections::HashSet;

use serde_json::Value;
use uuid::Uuid;

use super::{
    file::{self, AtifFile},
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

/// The trajectories of an uploaded document. Only a v2 file can hold several.
/// Errors are for the uploader and never quote content.
pub fn read(document: Value) -> Result<Vec<Document>, String> {
    let documents = match file::read(document)? {
        AtifFile::V1(trajectory) => vec![Document {
            identity: identity(&trajectory),
            trajectory,
        }],
        AtifFile::V2(file) => v2::read(file)
            .into_iter()
            .map(|root| Document {
                identity: root
                    .content_id
                    .unwrap_or_else(|| identity(&root.trajectory)),
                trajectory: root.trajectory,
            })
            .collect(),
    };
    Ok(documents)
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
    validate_steps(trajectory)?;
    validate_turns(trajectory)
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

/// A turn is stored once by its id, so an id that doesn't tell turns apart would
/// lose some, and one that changes would store them again.
fn validate_turns(trajectory: &Value) -> Result<(), String> {
    let turns = reader::turns(trajectory, Extension::read(trajectory, None).as_ref());
    if !turns.is_empty() && reader::text(trajectory, "trajectory_id").is_none() {
        return Err("a trajectory with turns needs a trajectory_id".to_string());
    }
    let mut seen = HashSet::new();
    for turn in &turns {
        if !seen.insert(turn.id) {
            return Err(format!(
                "steps[{}].extra.lmnr.turn_id is already another turn's",
                turn.steps.start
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
    match reader::text(document, "trajectory_id") {
        Some(id) => bounded(id.to_string()),
        None => hashed(document),
    }
}

/// [`identity`] of one turn of a trajectory.
pub fn turn_identity(trajectory_identity: &str, turn_id: &str) -> String {
    bounded(format!("{trajectory_identity}#{turn_id}"))
}

/// An identity is an indexed Postgres value: bounded, and without NULs.
fn bounded(id: String) -> String {
    if id.len() <= MAX_ID_BYTES && !id.contains('\0') {
        id
    } else {
        hashed(&Value::String(id))
    }
}

fn hashed(value: &Value) -> String {
    format!("blake3:{}", hex::encode(content_hash(value)))
}

/// The trace a trajectory is stored as. Never one of the trajectory's own
/// `trace_ids`, which a live trace may hold.
pub fn trace_id(project_id: Uuid, identity: &str) -> Uuid {
    Uuid::new_v5(&project_id, format!("atif:{identity}").as_bytes())
}

/// The trace of one turn of the trajectory stored as `trace_id`.
pub fn turn_trace_id(trace_id: Uuid, turn_id: &str) -> Uuid {
    Uuid::new_v5(&trace_id, format!("turn:{turn_id}").as_bytes())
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

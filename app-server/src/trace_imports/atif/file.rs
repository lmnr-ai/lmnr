//! Reads an ATIF file of either version: tells which it is, and puts a v2
//! file's records together. What the records mean is up to the caller, so any
//! reader of ATIF can start from here.

use std::collections::HashMap;

use serde_json::Value;

use super::reader;

/// Where the `atif` package keeps v1 fields that v2 has no place for, when it
/// converts a v1 file.
pub const V1_NAMESPACE: &str = "com.harborframework.v1";
/// How deep trajectories may nest. A flat file could otherwise chain thousands.
pub const MAX_DEPTH: usize = 16;

pub enum AtifFile {
    /// The document as it came, not validated.
    V1(Value),
    V2(V2File),
}

/// A v2 trajectories file. No trajectory is its own ancestor, and none is
/// nested deeper than [`MAX_DEPTH`].
pub struct V2File {
    pub version: String,
    /// In the file's order.
    pub trajectories: Vec<TrajectoryRecord>,
    /// Indexes of all `trajectories`, each after its parent's.
    pub parents_first: Vec<usize>,
}

/// A `trajectory` record with its `step` records.
pub struct TrajectoryRecord {
    /// Unique in the file.
    pub id: String,
    pub session_id: Option<String>,
    /// The record's `trajectory`, and each step record's `step`. Not validated.
    pub body: Value,
    pub steps: Vec<Value>,
    /// Indexes into [`V2File::trajectories`]. One whose parent is in another
    /// file has none.
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// The parent's action that spawned it.
    pub parent_action_id: Option<String>,
}

/// Reads a v1 document as JSON, the records of a v2 file as an array, or either
/// file's text. Errors are for whoever sent the file and never quote content.
pub fn read(file: Value) -> Result<AtifFile, String> {
    let file = match file {
        Value::String(text) => parse_text(&text)?,
        file => file,
    };
    match file {
        Value::Array(records) if records.first().is_some_and(is_first_record) => {
            read_records(records).map(AtifFile::V2)
        }
        file if is_v2_object(&file) => {
            Err("an ATIF v2 file is NDJSON: send its text, or an array of its records".to_string())
        }
        file => Ok(AtifFile::V1(file)),
    }
}

/// Told apart by content as the v2 spec asks (`v1-migration.md`), never by a
/// file name.
fn parse_text(text: &str) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let first_line = text.lines().next().unwrap_or_default();
    match serde_json::from_str(first_line) {
        Ok(record) if is_first_record(&record) => parse_lines(text).map(Value::Array),
        Ok(document) if first_line.len() == text.len() => Ok(document),
        _ => serde_json::from_str(text)
            .map_err(|_| "the text is not an ATIF trajectory file".to_string()),
    }
}

/// A single record of a v2 file, or something that only claims to be v2.
fn is_v2_object(document: &Value) -> bool {
    is_first_record(document)
        || reader::text(document, "schema_version")
            .is_some_and(|version| version.starts_with("ATIF-v2"))
}

/// Whether `record` can be the first line of a v2 file: its header, or an event
/// of a stream that has none.
fn is_first_record(record: &Value) -> bool {
    matches!(reader::text(record, "type"), Some("meta" | "event")) && record.get("steps").is_none()
}

fn parse_lines(text: &str) -> Result<Vec<Value>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(index, line)| {
            serde_json::from_str(line).map_err(|_| format!("line {} is not valid JSON", index + 1))
        })
        .collect()
}

fn read_records(records: Vec<Value>) -> Result<V2File, String> {
    let version = check_header(records.first().unwrap_or(&Value::Null))?;
    let trajectories = group(records)?;
    let parents_first = parents_first(&trajectories)?;
    Ok(V2File {
        version,
        trajectories,
        parents_first,
    })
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

/// Steps may come before, or interleaved with, other trajectories' records.
/// Records of an unknown type are skipped, as the spec asks.
fn group(records: Vec<Value>) -> Result<Vec<TrajectoryRecord>, String> {
    let mut trajectories: Vec<TrajectoryRecord> = Vec::new();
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
        if by_id.insert(id.clone(), trajectories.len()).is_some() {
            return Err("two trajectories have the same trajectory_id".to_string());
        }
        let session_id = reader::text(&record, "session_id").map(str::to_string);
        let body = take(record, "trajectory");
        trajectories.push(TrajectoryRecord {
            id,
            session_id,
            parent_action_id: reader::text(&body, "parent_action_id").map(str::to_string),
            body,
            steps: Vec::new(),
            parent: None,
            children: Vec::new(),
        });
    }
    if trajectories.is_empty() {
        return Err("the file has no trajectory records".to_string());
    }
    for (id, record) in steps {
        let index = *by_id
            .get(&id)
            .ok_or("a step's trajectory_id names no trajectory of the file")?;
        trajectories[index].steps.push(take(record, "step"));
    }
    for index in 0..trajectories.len() {
        // A parent in another file leaves its child a root.
        let parent = reader::text(&trajectories[index].body, "parent_trajectory_id")
            .and_then(|id| by_id.get(id))
            .copied();
        trajectories[index].parent = parent;
        if let Some(parent) = parent {
            trajectories[parent].children.push(index);
        }
    }
    Ok(trajectories)
}

/// Every index, parents before children.
fn parents_first(trajectories: &[TrajectoryRecord]) -> Result<Vec<usize>, String> {
    let mut level: Vec<usize> = (0..trajectories.len())
        .filter(|&index| trajectories[index].parent.is_none())
        .collect();
    let mut order = Vec::with_capacity(trajectories.len());
    let mut depth = 0;
    while !level.is_empty() {
        if depth > MAX_DEPTH {
            return Err(format!("trajectories nest more than {MAX_DEPTH} deep"));
        }
        order.extend_from_slice(&level);
        level = level
            .iter()
            .flat_map(|&index| trajectories[index].children.iter().copied())
            .collect();
        depth += 1;
    }
    if order.len() < trajectories.len() {
        return Err("some trajectories are their own ancestors".to_string());
    }
    Ok(order)
}

fn take(mut record: Value, key: &str) -> Value {
    record.get_mut(key).map(Value::take).unwrap_or_default()
}

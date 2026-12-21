//! A signal's output fields: what the evaluator fills in for each event. Stored signals keep
//! them in `signals.fields`; Signals API requests define them inline. Nothing stores a JSON
//! Schema: the evaluator compiles one per run ([`llm_schema`]). On the wire fields are an
//! object keyed by field name ([`by_name`]), in storage a list.
//!
//! A stored field's name may be a dotted path of identifiers (`metadata.field`): migration 0143
//! flattened nested schemas that way, and a payload key is the field name as is.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub const MAX_FIELDS: usize = 20;
/// Every mode of the Signals API takes the same enums, and `/v1/decide` labels each option with
/// one letter, `A` to `Z`. Keep in sync with `MAX_ENUM_OPTIONS` in
/// `frontend/lib/signals/fields.ts` and the `26` in migrations 0143/0144.
pub const MAX_ENUM_OPTIONS: usize = 26;
/// Score options are worth 0, 1, … in order ([`score_value`]); `/v1/decide` scores are 0 to 5.
pub const MAX_SCORE_OPTIONS: usize = 6;
pub const MAX_FIELD_NAME_LEN: usize = 64;
/// The key of a field's explanation, after its name: `<name>_explanation`.
pub const EXPLANATION_SUFFIX: &str = "_explanation";
/// The key of a field's evidence, after its name: `<name>_evidence`.
pub const EVIDENCE_SUFFIX: &str = "_evidence";
/// Laminar writes these keys next to a field's, so no new field name may end with one
/// ([`new_reserved_name_problems`]). Fields stored before the rule keep their names. Keep in
/// sync with `RESERVED_SUFFIXES` in `frontend/lib/signals/fields.ts`.
pub const RESERVED_SUFFIXES: [&str; 2] = [EXPLANATION_SUFFIX, EVIDENCE_SUFFIX];

static FIELD_NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*$").unwrap());

/// One output field: a key of every event's payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Field {
    /// The payload key: an identifier, or a dotted path of identifiers (`metadata.field`).
    pub name: String,
    #[serde(flatten)]
    pub kind: FieldKind,
    /// What the field holds, for the evaluator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

// Each option says whether its answer needs an explanation, so `explain` can't name an
// answer the field doesn't have.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[schemars(transform = crate::utils::describe_type_tags)]
pub enum FieldKind {
    /// Free text.
    String,
    /// Any number.
    Number,
    /// `true` or `false`. Options say what an answer means, or mark it to explain.
    Boolean {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<BooleanOption>,
    },
    /// One of 2 to 26 named options.
    Enum { options: Vec<EnumOption> },
    /// 0, 1, … in the order of 2 to 6 described options.
    Score { options: Vec<ScoreOption> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BooleanOption {
    pub value: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explain: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EnumOption {
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explain: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ScoreOption {
    /// Required; read as optional so a missing one is reported with the other problems.
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explain: bool,
}

/// The value of the score option at `index`: scores count from 0. Every score value the API
/// reads or writes goes through here.
pub fn score_value(index: usize) -> u8 {
    index as u8
}

/// Fields on the wire: an object keyed by field name, in order, so a field's body is a
/// [`Field`] without its name. `#[serde(with = "fields::by_name")]` on a `Vec<Field>`.
pub mod by_name {
    use std::collections::BTreeMap;

    use indexmap::IndexMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;

    use super::{Field, FieldKind};

    /// One field without its name, the value under its name.
    #[derive(Deserialize, schemars::JsonSchema)]
    pub struct Body {
        #[serde(flatten)]
        kind: FieldKind,
        /// What the field holds, for the evaluator.
        #[serde(default)]
        description: Option<String>,
    }

    /// The wire shape, for `#[schemars(with = ...)]`; the order is kept, which this type can't say.
    pub type Schema = BTreeMap<String, Body>;

    #[derive(Serialize)]
    struct BodyRef<'a> {
        #[serde(flatten)]
        kind: &'a FieldKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: &'a Option<String>,
    }

    pub fn serialize<S: Serializer>(fields: &[Field], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(fields.iter().map(|field| {
            let body = BodyRef {
                kind: &field.kind,
                description: &field.description,
            };
            (&field.name, body)
        }))
    }

    #[cfg_attr(not(feature = "signals"), allow(dead_code))]
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Field>, D::Error> {
        deserialize_option(deserializer)?
            .ok_or_else(|| serde::de::Error::custom("fields must be an object keyed by field name"))
    }

    /// [`deserialize`] for an `Option<Vec<Field>>` with `#[serde(default)]`: `null` reads as
    /// absent, like every other optional key.
    pub fn deserialize_option<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<Field>>, D::Error> {
        let bodies = Option::<IndexMap<String, Body>>::deserialize(deserializer)?;
        Ok(bodies.map(|bodies| {
            bodies
                .into_iter()
                .map(|(name, body)| Field {
                    name,
                    kind: body.kind,
                    description: body.description,
                })
                .collect()
        }))
    }

    pub fn to_value(fields: &[Field]) -> Value {
        serialize(fields, serde_json::value::Serializer).unwrap_or_default()
    }
}

/// An empty description is no description, on the field and on its options. A boolean's options
/// are kept `true` first, and only when they describe or explain the answer.
pub fn normalize_fields(fields: Vec<Field>) -> Vec<Field> {
    fields
        .into_iter()
        .map(|mut field| {
            field.description = field.description.filter(|d| !d.is_empty());
            let drop_empty = |d: &mut Option<String>| *d = d.take().filter(|d| !d.is_empty());
            match &mut field.kind {
                FieldKind::Enum { options } => options
                    .iter_mut()
                    .for_each(|o| drop_empty(&mut o.description)),
                FieldKind::Boolean { options } => {
                    options
                        .iter_mut()
                        .for_each(|o| drop_empty(&mut o.description));
                    // One stored form, `true` first and no option that says nothing, so the
                    // signal form saves back exactly what it loaded.
                    options.retain(|o| o.description.is_some() || o.explain);
                    options.sort_by_key(|o| !o.value);
                }
                _ => {}
            }
            field
        })
        .collect()
}

impl Field {
    /// The answers to explain, in option order.
    pub fn explained(&self) -> Vec<Value> {
        match &self.kind {
            FieldKind::Boolean { options } => options
                .iter()
                .filter(|o| o.explain)
                .map(|o| Value::Bool(o.value))
                .collect(),
            FieldKind::Enum { options } => options
                .iter()
                .filter(|o| o.explain)
                .map(|o| Value::String(o.value.clone()))
                .collect(),
            FieldKind::Score { options } => options
                .iter()
                .enumerate()
                .filter(|(_, o)| o.explain)
                .map(|(i, _)| Value::from(score_value(i)))
                .collect(),
            FieldKind::String | FieldKind::Number => Vec::new(),
        }
    }
}

/// Whether `name` ends with one of [`RESERVED_SUFFIXES`].
pub fn is_reserved_name(name: &str) -> bool {
    RESERVED_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

pub fn reserved_name_problem(name: &str) -> String {
    format!(
        "field name \"{name}\" ends with \"{EXPLANATION_SUFFIX}\" or \"{EVIDENCE_SUFFIX}\", which \
         Laminar keeps for a field's explanation and evidence"
    )
}

/// A reserved name ([`is_reserved_name`]) on each field `stored` doesn't already have.
pub fn new_reserved_name_problems(fields: &[Field], stored: &[Field]) -> Vec<String> {
    fields
        .iter()
        .filter(|f| is_reserved_name(&f.name) && !stored.iter().any(|s| s.name == f.name))
        .map(|f| reserved_name_problem(&f.name))
        .collect()
}

/// Every problem with the fields' shape. The size limits ([`limit_problems`]) and reserved names
/// ([`new_reserved_name_problems`]) are separate: signals stored before them may break them.
pub fn check_fields(fields: &[Field]) -> Vec<String> {
    let mut problems = Vec::new();
    if fields.is_empty() {
        problems.push("fields must not be empty".to_string());
    }
    let mut seen = HashSet::new();
    for field in fields {
        let name = &field.name;
        if !FIELD_NAME_RE.is_match(name) {
            problems.push(format!(
                "field name \"{name}\" must be an identifier or a dotted path of identifiers \
                 (letters, digits and _, not starting with a digit)"
            ));
        } else if !seen.insert(name.as_str()) {
            problems.push(format!("field \"{name}\" appears twice"));
        }
        match &field.kind {
            FieldKind::Boolean { options } => {
                if options.len() > 2 || options.len() == 2 && options[0].value == options[1].value {
                    problems.push(format!(
                        "field \"{name}\": a boolean takes at most one option for true and one \
                         for false"
                    ));
                }
            }
            FieldKind::Enum { options } => {
                if options.len() < 2 {
                    problems.push(format!(
                        "field \"{name}\": an enum needs at least 2 options"
                    ));
                }
                let mut values = HashSet::new();
                if options
                    .iter()
                    .any(|o| o.value.trim().is_empty() || !values.insert(o.value.as_str()))
                {
                    problems.push(format!(
                        "field \"{name}\": enum options must be distinct and not empty"
                    ));
                }
            }
            FieldKind::Score { options } => {
                if !(2..=MAX_SCORE_OPTIONS).contains(&options.len()) {
                    problems.push(format!(
                        "field \"{name}\": a score needs 2 to {MAX_SCORE_OPTIONS} options"
                    ));
                }
                if options.iter().any(|o| o.description.trim().is_empty()) {
                    problems.push(format!(
                        "field \"{name}\": every score option needs a description"
                    ));
                }
            }
            FieldKind::String | FieldKind::Number => {}
        }
    }
    problems
}

pub fn limit_problems(fields: &[Field]) -> Vec<String> {
    let mut problems = Vec::new();
    if fields.len() > MAX_FIELDS {
        problems.push(format!("a signal takes at most {MAX_FIELDS} fields"));
    }
    for field in fields {
        if field.name.len() > MAX_FIELD_NAME_LEN {
            problems.push(format!(
                "field name \"{}\" is longer than {MAX_FIELD_NAME_LEN} characters",
                field.name
            ));
        }
        if let FieldKind::Enum { options } = &field.kind
            && options.len() > MAX_ENUM_OPTIONS
        {
            problems.push(format!(
                "field \"{}\": an enum takes at most {MAX_ENUM_OPTIONS} options",
                field.name
            ));
        }
    }
    problems
}

/// What only the Signals API takes so far: explanations, which a stored signal's evaluator
/// can't write yet.
pub fn stored_signal_problems(fields: &[Field]) -> Vec<String> {
    let mut problems = Vec::new();
    for field in fields {
        if !field.explained().is_empty() {
            problems.push(format!(
                "field \"{}\": explanations are not supported on stored signals yet",
                field.name
            ));
        }
    }
    problems
}

/// The fields' JSON Schema: every field required, in order.
pub fn to_json_schema(fields: &[Field]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|field| (field.name.clone(), property(field)))
        .collect();
    let required: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    json!({ "type": "object", "properties": properties, "required": required })
}

/// The JSON Schema the evaluator submits: [`to_json_schema`], plus an optional
/// `<field>_explanation` for each field with answers to explain.
#[cfg_attr(not(feature = "signals"), allow(dead_code))]
pub fn llm_schema(fields: &[Field]) -> Value {
    let mut properties = Map::new();
    for field in fields {
        properties.insert(field.name.clone(), property(field));
        let explained = field.explained();
        if explained.is_empty() {
            continue;
        }
        let values = explained
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let name = &field.name;
        properties.insert(
            format!("{name}{EXPLANATION_SUFFIX}"),
            json!({
                "type": "string",
                "description": format!(
                    "Why {name} has its answer, citing the steps that show it. Write it only \
                     when {name} is one of: {values}; leave it out otherwise."
                ),
            }),
        );
    }
    let required: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    json!({ "type": "object", "properties": properties, "required": required })
}

/// One field's JSON Schema property.
pub fn property(field: &Field) -> Value {
    let mut property = match &field.kind {
        FieldKind::String => json!({ "type": "string" }),
        FieldKind::Number => json!({ "type": "number" }),
        FieldKind::Boolean { .. } => json!({ "type": "boolean" }),
        FieldKind::Enum { options } => {
            let values: Vec<&str> = options.iter().map(|o| o.value.as_str()).collect();
            json!({ "type": "string", "enum": values })
        }
        FieldKind::Score { options } => {
            let values: Vec<u8> = (0..options.len()).map(score_value).collect();
            json!({ "type": "integer", "enum": values })
        }
    };
    let meanings: Vec<String> = match &field.kind {
        FieldKind::Boolean { options } => options
            .iter()
            .filter_map(|o| meaning(o.value, o.description.as_deref()))
            .collect(),
        FieldKind::Enum { options } => options
            .iter()
            .filter_map(|o| meaning(&o.value, o.description.as_deref()))
            .collect(),
        FieldKind::Score { options } => options
            .iter()
            .enumerate()
            .map(|(i, o)| format!("{}: {}", score_value(i), o.description.trim()))
            .collect(),
        _ => Vec::new(),
    };
    let mut description = field.description.clone().unwrap_or_default();
    if !meanings.is_empty() {
        description = format!("{description} Options: {}.", meanings.join("; "))
            .trim()
            .to_string();
    }
    if !description.is_empty() {
        property["description"] = Value::String(description);
    }
    property
}

/// `value: description` for an option with a description.
fn meaning(value: impl std::fmt::Display, description: Option<&str>) -> Option<String> {
    let description = description.map(str::trim).filter(|d| !d.is_empty())?;
    Some(format!("{value}: {description}"))
}

/// Fields from an output JSON Schema, for clients that still send `structuredOutput`. Takes only
/// a schema that `fields` express exactly: string, number and boolean properties, string enums,
/// descriptions, and `required` listing every property. Fields follow the `required` order.
pub fn from_json_schema(schema: &Value) -> Result<Vec<Field>, String> {
    let unsupported = |what: String| {
        format!("structuredOutput {what}; send `fields` instead, which every signal now takes")
    };
    let obj = schema
        .as_object()
        .ok_or_else(|| unsupported("must be an object".to_string()))?;
    for (key, value) in obj {
        let allowed = match key.as_str() {
            "type" => value == "object",
            "properties" | "required" => true,
            "additionalProperties" => value == &Value::Bool(false),
            _ => false,
        };
        if !allowed {
            return Err(unsupported(format!("has an unsupported \"{key}\"")));
        }
    }
    let properties = obj
        .get("properties")
        .and_then(Value::as_object)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| unsupported("needs at least one property".to_string()))?;
    let required: Vec<&str> = obj
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let listed: HashSet<&str> = required.iter().copied().collect();
    if required.len() != properties.len() || !properties.keys().all(|k| listed.contains(k.as_str()))
    {
        return Err(unsupported(
            "must list exactly its properties in `required`".to_string(),
        ));
    }

    required
        .into_iter()
        .map(|name| {
            let prop = properties[name]
                .as_object()
                .ok_or_else(|| unsupported(format!("property \"{name}\" must be an object")))?;
            if let Some(key) = prop
                .keys()
                .find(|k| !matches!(k.as_str(), "type" | "description" | "enum"))
            {
                return Err(unsupported(format!(
                    "property \"{name}\" has an unsupported \"{key}\""
                )));
            }
            let description = match prop.get("description") {
                None => None,
                Some(Value::String(d)) => Some(d.clone()),
                Some(_) => {
                    return Err(unsupported(format!(
                        "property \"{name}\" description must be a string"
                    )));
                }
            };
            let kind = match (prop.get("type").and_then(Value::as_str), prop.get("enum")) {
                (Some("string"), Some(values)) => FieldKind::Enum {
                    options: values
                        .as_array()
                        .and_then(|values| {
                            values
                                .iter()
                                .map(|v| {
                                    v.as_str().map(|value| EnumOption {
                                        value: value.to_string(),
                                        description: None,
                                        explain: false,
                                    })
                                })
                                .collect()
                        })
                        .ok_or_else(|| {
                            unsupported(format!("property \"{name}\" enum must list strings"))
                        })?,
                },
                (Some("string"), None) => FieldKind::String,
                (Some("number"), None) => FieldKind::Number,
                (Some("boolean"), None) => FieldKind::Boolean {
                    options: Vec::new(),
                },
                _ => {
                    return Err(unsupported(format!(
                        "property \"{name}\" must be a string, number or boolean, with `enum` \
                         only on a string"
                    )));
                }
            };
            Ok(Field {
                name: name.to_string(),
                kind,
                description,
            })
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests;

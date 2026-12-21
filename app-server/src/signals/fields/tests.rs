use serde_json::json;

use super::*;

fn fields(value: Value) -> Vec<Field> {
    serde_json::from_value(value).unwrap()
}

/// One field of each kind a stored signal takes, and the schema the evaluator gets for them.
pub(crate) fn every_stored_kind() -> (Value, Value) {
    let fields = json!([
        { "name": "description", "type": "string", "description": "What went wrong" },
        { "name": "count", "type": "number" },
        { "name": "metadata.passed", "type": "boolean", "description": "Did it pass" },
        { "name": "refunded", "type": "boolean", "options": [{ "value": true, "description": "money went back" }] },
        { "name": "severity", "type": "enum", "options": [{ "value": "low" }, { "value": "high" }] },
        { "name": "task", "type": "enum", "description": "The task.", "options": [
            { "value": "refund", "description": "money back" }, { "value": "lookup" }
        ] },
        { "name": "quality", "type": "score", "options": [{ "description": "bad" }, { "description": "good" }] }
    ]);
    let schema = json!({
        "type": "object",
        "properties": {
            "description": { "type": "string", "description": "What went wrong" },
            "count": { "type": "number" },
            "metadata.passed": { "type": "boolean", "description": "Did it pass" },
            "refunded": { "type": "boolean", "description": "Options: true: money went back." },
            "severity": { "type": "string", "enum": ["low", "high"] },
            "task": {
                "type": "string",
                "enum": ["refund", "lookup"],
                "description": "The task. Options: refund: money back."
            },
            "quality": {
                "type": "integer",
                "enum": [0, 1],
                "description": "Options: 0: bad; 1: good."
            }
        },
        "required": ["description", "count", "metadata.passed", "refunded", "severity", "task", "quality"]
    });
    (fields, schema)
}

/// The schema signals stored before migration 0145 held; their evaluator must keep getting it.
#[test]
fn stored_fields_compile_the_schema_signals_stored() {
    let (value, expected) = every_stored_kind();
    let stored = fields(value);
    assert!(stored_signal_problems(&stored).is_empty());
    for compiled in [to_json_schema(&stored), llm_schema(&stored)] {
        // Compared as text too: property order follows the fields.
        assert_eq!(compiled.to_string(), expected.to_string());
    }
}

#[test]
fn the_llm_schema_offers_an_explanation_only_where_asked() {
    let schema = llm_schema(&fields(json!([
        { "name": "ok", "type": "boolean", "options": [{ "value": false, "explain": true }] },
        { "name": "kind", "type": "enum", "options": [{ "value": "a" }, { "value": "b" }] }
    ])));
    let keys: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["ok", "ok_explanation", "kind"]);
    assert_eq!(schema["required"], json!(["ok", "kind"]));
}

#[test]
fn round_trips_through_json() {
    let value = json!([
        { "name": "kind", "type": "enum", "options": [{ "value": "a" }, { "value": "b" }] },
        { "name": "ok", "type": "boolean" },
        { "name": "quality", "type": "score", "options": [{ "description": "bad" }, { "description": "good" }] }
    ]);
    assert_eq!(serde_json::to_value(fields(value.clone())).unwrap(), value);
}

#[test]
fn names_are_identifiers_or_dotted_paths() {
    for good in [
        "reason",
        "_x",
        "metadata.user_id",
        "a.b.c",
        "explanation",
        "refund.explanation",
        "evidence_count",
        "ok_explanations",
        "_lmnr_x",
    ] {
        let f = fields(json!([{ "name": good, "type": "string" }]));
        assert!(check_fields(&f).is_empty(), "{good} must be accepted");
        assert!(
            new_reserved_name_problems(&f, &[]).is_empty(),
            "{good} is not reserved"
        );
    }
    for bad in [
        "1st",
        "has space",
        "dash-name",
        "",
        "a..b",
        ".a",
        "a.",
        "a.1b",
    ] {
        let f = fields(json!([{ "name": bad, "type": "string" }]));
        assert_eq!(check_fields(&f).len(), 1, "{bad:?} must be rejected");
    }
}

#[test]
fn only_new_fields_take_no_reserved_name() {
    for reserved in [
        "ok_explanation",
        "ok_evidence",
        "_explanation",
        "a.b_evidence",
    ] {
        let f = fields(json!([{ "name": reserved, "type": "string" }]));
        assert!(check_fields(&f).is_empty(), "{reserved} has a valid shape");
        assert_eq!(
            new_reserved_name_problems(&f, &[]).len(),
            1,
            "{reserved} is new"
        );
    }

    let stored = fields(json!([
        { "name": "ok", "type": "boolean" },
        { "name": "ok_explanation", "type": "string" }
    ]));
    let edited = fields(json!([
        { "name": "ok", "type": "boolean" },
        { "name": "ok_explanation", "type": "string", "description": "Why" },
        { "name": "kind_evidence", "type": "string" }
    ]));
    assert_eq!(
        new_reserved_name_problems(&edited, &stored),
        [reserved_name_problem("kind_evidence")]
    );
}

#[test]
fn shape_problems_are_listed_together() {
    let problems = check_fields(&fields(json!([
        { "name": "a", "type": "enum", "options": [{ "value": "x" }] },
        { "name": "a", "type": "enum", "options": [{ "value": "x" }, { "value": " " }] },
        { "name": "s", "type": "score", "options": [{ "description": "low" }, {}] },
        { "name": "b", "type": "boolean", "options": [{ "value": true }, { "value": true }] }
    ])));
    assert_eq!(problems.len(), 5, "{problems:#?}");
    assert!(!check_fields(&[]).is_empty());
}

#[test]
fn limits_are_separate_from_the_shape() {
    let many: Vec<Value> = (0..=MAX_FIELDS)
        .map(|i| json!({ "name": format!("f{i}"), "type": "string" }))
        .collect();
    let many = fields(Value::Array(many));
    assert!(check_fields(&many).is_empty());
    assert_eq!(limit_problems(&many).len(), 1);

    let options: Vec<Value> = (0..=MAX_ENUM_OPTIONS)
        .map(|i| json!({ "value": format!("o{i}") }))
        .collect();
    let wide = fields(json!([
        { "name": "kind", "type": "enum", "options": options },
        { "name": "n".repeat(MAX_FIELD_NAME_LEN + 1), "type": "string" }
    ]));
    assert!(check_fields(&wide).is_empty());
    assert_eq!(limit_problems(&wide).len(), 2);
}

#[test]
fn stored_signals_take_what_the_form_edits() {
    let plain = fields(json!([
        { "name": "kind", "type": "enum", "options": [{ "value": "a", "description": "A" }, { "value": "b" }] },
        { "name": "q", "type": "score", "options": [{ "description": "bad" }, { "description": "good" }] },
        { "name": "ok", "type": "boolean" },
        { "name": "done", "type": "boolean", "options": [{ "value": true, "description": "D" }, { "value": false }] }
    ]));
    assert!(stored_signal_problems(&plain).is_empty());

    let api_only = fields(json!([
        { "name": "q", "type": "score", "options": [{ "description": "bad", "explain": true }, { "description": "good" }] },
        { "name": "ok", "type": "boolean", "options": [{ "value": true, "explain": true }] },
        { "name": "kind", "type": "enum", "options": [{ "value": "a" }, { "value": "b", "explain": true }] }
    ]));
    assert_eq!(stored_signal_problems(&api_only).len(), 3);
}

#[test]
fn empty_descriptions_are_dropped_and_boolean_options_put_true_first() {
    let normalized = normalize_fields(fields(json!([
        { "name": "a", "type": "string", "description": "" },
        { "name": "b", "type": "enum", "options": [{ "value": "x", "description": "" }, { "value": "y" }] },
        { "name": "c", "type": "boolean", "options": [{ "value": true, "description": "" }] },
        { "name": "d", "type": "boolean", "options": [
            { "value": false, "description": "F" }, { "value": true, "description": "T" }
        ] }
    ])));
    assert_eq!(
        serde_json::to_value(normalized).unwrap(),
        json!([
            { "name": "a", "type": "string" },
            { "name": "b", "type": "enum", "options": [{ "value": "x" }, { "value": "y" }] },
            { "name": "c", "type": "boolean" },
            { "name": "d", "type": "boolean", "options": [
                { "value": true, "description": "T" }, { "value": false, "description": "F" }
            ] }
        ])
    );
}

#[test]
fn option_meanings_go_in_the_description() {
    let schema = to_json_schema(&fields(json!([
        { "name": "format", "type": "score", "options": [
            { "description": "ignores it" }, { "description": "in part" }, { "description": "fully" }
        ] },
        { "name": "task", "type": "enum", "description": "The task.", "options": [
            { "value": "refund", "description": "money back" }, { "value": "lookup" }
        ] },
        { "name": "ok", "type": "boolean", "description": "Did it pass?", "options": [
            { "value": false, "description": "a step failed" }, { "value": true, "description": " " }
        ] }
    ])));
    assert_eq!(schema["properties"]["format"]["enum"], json!([0, 1, 2]));
    assert_eq!(
        schema["properties"]["format"]["description"],
        json!("Options: 0: ignores it; 1: in part; 2: fully.")
    );
    assert_eq!(
        schema["properties"]["task"]["description"],
        json!("The task. Options: refund: money back.")
    );
    assert_eq!(
        schema["properties"]["ok"]["description"],
        json!("Did it pass? Options: false: a step failed.")
    );
}

#[test]
fn legacy_schemas_convert_in_required_order() {
    let converted = from_json_schema(&json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "reason": { "type": "string", "description": "why" },
            "level": { "type": "string", "enum": ["low", "high"] },
            "ok": { "type": "boolean" }
        },
        "required": ["ok", "reason", "level"]
    }))
    .unwrap();
    assert_eq!(
        serde_json::to_value(converted).unwrap(),
        json!([
            { "name": "ok", "type": "boolean" },
            { "name": "reason", "type": "string", "description": "why" },
            { "name": "level", "type": "enum", "options": [{ "value": "low" }, { "value": "high" }] }
        ])
    );
}

#[test]
fn legacy_schemas_fields_cannot_express_are_rejected() {
    let bad = [
        json!("text"),
        json!({ "type": "object", "properties": {}, "required": [] }),
        json!({ "type": "object", "properties": { "a": { "type": "string" } } }),
        json!({ "type": "object", "properties": { "a": { "type": "string" } }, "required": ["a", "b"] }),
        json!({ "type": "object", "properties": { "a": { "type": "integer" } }, "required": ["a"] }),
        json!({ "type": "object", "properties": { "a": { "type": "number", "enum": ["1"] } }, "required": ["a"] }),
        json!({ "type": "object", "properties": { "a": { "type": "string", "enum": [1, 2] } }, "required": ["a"] }),
        json!({ "type": "object", "properties": { "a": { "type": "string", "format": "email" } }, "required": ["a"] }),
        json!({ "type": "object", "title": "T", "properties": { "a": { "type": "string" } }, "required": ["a"] }),
        json!({ "type": "object", "properties": { "a": { "type": "object", "properties": {} } }, "required": ["a"] }),
    ];
    for schema in bad {
        let err = from_json_schema(&schema).expect_err(&schema.to_string());
        assert!(err.contains("send `fields` instead"), "{err}");
    }
}

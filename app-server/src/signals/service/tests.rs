use serde_json::json;

use super::*;

fn signal_input(structured_output: Value) -> SignalInput {
    SignalInput {
        name: "Test".to_string(),
        prompt: "Find things".to_string(),
        fields: None,
        structured_output: Some(structured_output),
        sample_rate: None,
        disabled: None,
        trigger: None,
        filters: None,
        llm_profile_id: None,
        model: None,
        emails: None,
        slack_channels: None,
        notify_me: None,
    }
}

fn valid_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "reason": { "type": "string", "description": "why" } },
        "required": ["reason"],
    })
}

fn span_name_trigger(names: &[&str]) -> Trigger {
    Trigger::SpanName {
        span_names: names.iter().map(|n| n.to_string()).collect(),
    }
}

#[test]
fn condition_columns_are_rejected_as_filters() {
    for column in ["root_span_finished", "span_name"] {
        let err = normalize_filters(vec![
            json!({ "column": column, "operator": "eq", "value": "true" }),
        ])
        .expect_err("a trigger condition column must not be accepted as a filter");
        let msg = err.to_string();
        assert!(
            msg.contains("WHEN") && msg.contains("`trigger`"),
            "error should point the caller at `trigger`, got: {msg}"
        );
    }
}

#[test]
fn unknown_filter_column_lists_the_supported_ones() {
    let err = normalize_filters(vec![
        json!({ "column": "nope", "operator": "eq", "value": "1" }),
    ])
    .expect_err("unknown filter column must be rejected");
    let msg = err.to_string();
    for expected in ["total_token_count", "status", "span_names", "tags"] {
        assert!(msg.contains(expected), "{expected} should be listed: {msg}");
    }
}

#[test]
fn trigger_maps_to_the_shapes_the_evaluator_fires_on() {
    // The evaluator compares the string "true", not a JSON boolean, and reads
    // span names via `includes` with an array.
    assert_eq!(
        Trigger::RootSpanFinished.to_conditions(),
        json!([{ "column": "root_span_finished", "operator": "eq", "value": "true" }])
    );
    assert_eq!(
        span_name_trigger(&["a", "b"]).to_conditions(),
        json!([{ "column": "span_name", "operator": "includes", "value": ["a", "b"] }])
    );

    for trigger in [Trigger::RootSpanFinished, span_name_trigger(&["agent.run"])] {
        assert_eq!(
            Trigger::from_conditions(&trigger.to_conditions()),
            Some(trigger.clone()),
            "{trigger:?} must survive a storage round trip"
        );
    }
}

#[test]
fn span_name_blanks_are_dropped_and_all_blank_rejected() {
    let normalized = span_name_trigger(&["  agent.run  ", "", "  "]).normalized();
    assert_eq!(normalized, span_name_trigger(&["agent.run"]));
    normalized.validate().expect("one real name is firable");

    assert!(
        span_name_trigger(&["", " "]).validate().is_err(),
        "an all-blank span name list can never match and must be rejected"
    );
}

#[test]
fn span_name_wins_when_both_condition_columns_are_stored() {
    // The evaluator ANDs conditions, so a row carrying both only fires on the
    // named span's batch — report that, not root-span-finished.
    assert_eq!(
        Trigger::from_conditions(&json!([
            { "column": "root_span_finished", "operator": "eq", "value": "true" },
            { "column": "span_name", "operator": "includes", "value": ["agent.run"] },
        ])),
        Some(span_name_trigger(&["agent.run"]))
    );
    assert_eq!(
        Trigger::from_conditions(
            &json!([{ "column": "span_name", "operator": "eq", "value": ["agent.run"] }])
        ),
        Some(span_name_trigger(&["agent.run"]))
    );
}

#[test]
fn conditions_this_enum_cannot_describe_are_not_reported() {
    for conditions in [
        json!([]),
        json!([{ "column": "total_token_count", "operator": "gt", "value": "1000" }]),
        json!([{ "column": "span_name", "operator": "gt", "value": ["a"] }]),
        json!([{ "column": "span_name", "operator": "includes", "value": ["", " "] }]),
        // `ne` fires when NONE of these spans finished. `Trigger::SpanName` can
        // only say the positive case, and `to_conditions` writes `includes`, so
        // reporting one would INVERT it if a later write round-tripped.
        json!([{ "column": "span_name", "operator": "ne", "value": ["agent.run"] }]),
        json!([
            { "column": "root_span_finished", "operator": "eq", "value": "true" },
            { "column": "span_name", "operator": "ne", "value": ["healthcheck"] },
        ]),
    ] {
        assert_eq!(
            Trigger::from_conditions(&conditions),
            None,
            "{conditions} must not be reported as a trigger"
        );
    }
}

#[test]
fn defaults_match_the_frontend_seed() {
    assert_eq!(default_trigger(), Trigger::RootSpanFinished);
    assert_eq!(
        default_filters(),
        vec![json!({ "column": "total_token_count", "operator": "gt", "value": "1000" })]
    );
}

/// Older clients still send `mode`; any value must be accepted and ignored.
#[test]
fn a_mode_from_an_older_client_is_ignored() {
    for mode in [
        json!("realtime"),
        json!("batch"),
        json!(1),
        json!("sometimes"),
    ] {
        let update: UpdateSignalInput =
            serde_json::from_value(json!({ "mode": mode.clone() })).unwrap();
        assert!(update.prompt.is_none() && update.trigger.is_none() && update.filters.is_none());

        let mut create = json!({
            "name": "Test",
            "prompt": "Find things",
            "structuredOutput": valid_schema(),
        });
        create["mode"] = mode;
        serde_json::from_value::<SignalInput>(create).unwrap();
    }
}

#[test]
fn trigger_type_must_be_a_known_variant() {
    assert!(
        serde_json::from_value::<Trigger>(json!({ "type": "rootSpanFinished" })).is_ok(),
        "the tag is camelCase"
    );
    assert!(
        serde_json::from_value::<Trigger>(json!({ "type": "root_span_finished" })).is_err(),
        "the stored column name is not the API tag"
    );
    assert!(
        serde_json::from_value::<Trigger>(json!({ "type": "spanName" })).is_err(),
        "spanName requires spanNames"
    );
    assert!(
        serde_json::from_value::<Trigger>(
            json!({ "type": "spanName", "spanNames": ["agent.run"] })
        )
        .is_ok()
    );
}

#[test]
fn total_token_count_string_is_trimmed() {
    let normalized = normalize_filters(vec![
        json!({ "column": "total_token_count", "operator": "gt", "value": "  1000  " }),
    ])
    .unwrap();
    assert_eq!(normalized[0]["value"], json!("1000"));
}

#[test]
fn non_finite_token_counts_are_rejected() {
    for value in ["NaN", "inf", "-inf", "", "   ", "abc"] {
        assert!(
            normalize_filters(vec![
                json!({ "column": "total_token_count", "operator": "gt", "value": value }),
            ])
            .is_err(),
            "{value:?} must be rejected as a token count"
        );
    }
}

#[test]
fn status_accepts_error_and_success_only() {
    for value in ["error", "success"] {
        assert!(
            normalize_filters(vec![
                json!({ "column": "status", "operator": "eq", "value": value }),
            ])
            .is_ok(),
            "{value} must be accepted"
        );
    }
    assert!(
        normalize_filters(vec![
            json!({ "column": "status", "operator": "eq", "value": "OK" }),
        ])
        .is_err(),
        "a status no trace can ever have must be rejected"
    );
}

#[test]
fn blank_span_names_filter_is_rejected() {
    // A live operator, so this exercises the value rule rather than the
    // operator check.
    for value in [json!([]), json!([" "]), json!(["", "  "])] {
        assert!(
            normalize_filters(vec![
                json!({ "column": "span_names", "operator": "not_includes", "value": value }),
            ])
            .is_err(),
            "blank span_names target {value} must be rejected"
        );
    }
}

/// Storage is always a list, so the evaluator — which honours only
/// `includes`/`not_includes` — never meets a scalar value.
#[test]
fn set_filters_require_a_list() {
    for column in ["span_names", "tags"] {
        let many = normalize_filters(vec![
            json!({ "column": column, "operator": "not_includes", "value": ["a", " b ", ""] }),
        ])
        .expect("a list is accepted");
        assert_eq!(
            many[0]["value"],
            json!(["a", "b"]),
            "{column} trims and drops blanks"
        );

        // A bare string is a caller bug, not something to coerce.
        for scalar in [json!("agent.run"), json!(42), json!(null)] {
            assert!(
                normalize_filters(vec![
                    json!({ "column": column, "operator": "includes", "value": scalar }),
                ])
                .is_err(),
                "{column} must reject the scalar {scalar}"
            );
        }
    }
}

/// Migration 0107 converted every row and the evaluator no longer honours the
/// pre-`includes` shape, so writing one back would create a dead filter.
#[test]
fn legacy_scalar_operators_are_rejected_for_set_columns() {
    for column in ["span_names", "tags"] {
        for operator in ["eq", "ne"] {
            assert!(
                normalize_filters(vec![
                    json!({ "column": column, "operator": operator, "value": "agent.run" }),
                ])
                .is_err(),
                "{column} must reject the legacy {operator} shape"
            );
        }
    }
}

#[test]
fn filter_operators_are_checked_per_column() {
    assert!(
        normalize_filters(vec![
            json!({ "column": "status", "operator": "gt", "value": "error" }),
        ])
        .is_err(),
        "status is not orderable"
    );
    assert!(
        normalize_filters(vec![
            json!({ "column": "total_token_count", "operator": "includes", "value": "10" }),
        ])
        .is_err(),
        "a number column has no set membership"
    );
}

#[test]
fn name_is_trimmed_for_storage() {
    let mut input = signal_input(valid_schema());
    input.name = "  Padded  ".to_string();
    validate_signal_input(&mut input).unwrap();
    assert_eq!(input.name, "Padded");
}

#[test]
fn patch_name_uses_create_validation() {
    assert_eq!(validate_signal_name("  Renamed  ").unwrap(), "Renamed");
    assert!(validate_signal_name("   ").is_err());
    assert!(validate_signal_name(&"a".repeat(SIGNAL_NAME_MAX_LEN + 1)).is_err());
}

#[test]
fn patch_name_null_and_omitted_are_unchanged() {
    let omitted: UpdateSignalInput = serde_json::from_value(json!({})).unwrap();
    let null: UpdateSignalInput = serde_json::from_value(json!({ "name": null })).unwrap();
    assert!(omitted.name.is_none());
    assert!(null.name.is_none());
}

#[test]
fn blank_name_and_prompt_are_rejected() {
    let mut blank_name = signal_input(valid_schema());
    blank_name.name = "   ".to_string();
    assert!(validate_signal_input(&mut blank_name).is_err());

    let mut blank_prompt = signal_input(valid_schema());
    blank_prompt.prompt = "  ".to_string();
    assert!(validate_signal_input(&mut blank_prompt).is_err());
}

#[test]
fn create_rejects_an_unfirable_span_name_trigger() {
    let mut input = signal_input(valid_schema());
    input.trigger = Some(span_name_trigger(&["", "  "]));
    assert!(
        validate_signal_input(&mut input).is_err(),
        "a signal that could never fire must not be created silently"
    );
}

#[test]
fn name_length_limit_counts_characters() {
    let mut at_limit = signal_input(valid_schema());
    at_limit.name = "é".repeat(SIGNAL_NAME_MAX_LEN);
    validate_signal_input(&mut at_limit).expect("255 multibyte chars is within the limit");

    let mut over = signal_input(valid_schema());
    over.name = "a".repeat(SIGNAL_NAME_MAX_LEN + 1);
    assert!(validate_signal_input(&mut over).is_err());
}

#[test]
fn sample_rate_bounds_are_enforced() {
    for rate in [0i64, 96, -5] {
        let mut input = signal_input(valid_schema());
        input.sample_rate = Some(rate);
        assert!(
            validate_signal_input(&mut input).is_err(),
            "sampleRate {rate} must be rejected"
        );
    }
    for rate in [1i64, 50, 95] {
        let mut input = signal_input(valid_schema());
        input.sample_rate = Some(rate);
        assert!(validate_signal_input(&mut input).is_ok());
    }
}

fn fields_input(fields: Value) -> SignalInput {
    SignalInput {
        fields: Some(serde_json::from_value(fields).unwrap()),
        structured_output: None,
        ..signal_input(Value::Null)
    }
}

#[test]
fn legacy_structured_output_becomes_fields() {
    let mut input = signal_input(json!({
        "type": "object",
        "properties": {
            "reason": { "type": "string", "description": "" },
            "level": { "type": "string", "enum": ["low", "high"] },
        },
        "required": ["level", "reason"],
    }));
    let fields = validate_signal_input(&mut input).unwrap();
    assert_eq!(
        serde_json::to_value(fields).unwrap(),
        json!([
            { "name": "level", "type": "enum", "options": [{ "value": "low" }, { "value": "high" }] },
            { "name": "reason", "type": "string" },
        ])
    );
}

#[test]
fn legacy_schemas_fields_cannot_express_are_rejected() {
    for schema in [
        json!({ "type": "object", "properties": { "a": { "type": "string" } } }),
        json!({ "type": "object", "properties": { "a": { "type": "string", "format": "email" } }, "required": ["a"] }),
        json!({ "type": "object", "properties": { "a": { "type": "string", "enum": ["x"] } }, "required": ["a"] }),
        json!({ "type": "object", "properties": {}, "required": [] }),
    ] {
        let err = validate_signal_input(&mut signal_input(schema.clone()))
            .expect_err(&schema.to_string());
        assert!(matches!(err, CrudError::Validation(_)), "{schema}");
    }
}

#[test]
fn fields_or_structured_output_but_not_both() {
    let mut neither = fields_input(json!([]));
    neither.fields = None;
    assert!(validate_signal_input(&mut neither).is_err());

    let mut both = fields_input(json!([{ "name": "a", "type": "string" }]));
    both.structured_output = Some(valid_schema());
    assert!(validate_signal_input(&mut both).is_err());

    let mut fields = fields_input(json!([{ "name": "a.b", "type": "number" }]));
    assert!(validate_signal_input(&mut fields).is_ok());
}

#[test]
fn created_fields_are_checked_for_shape_kind_and_limits() {
    let score = json!([{ "name": "q", "type": "score", "options": [{ "description": "bad" }, { "description": "good" }] }]);
    let described = json!([{ "name": "level", "type": "enum", "options": [
        { "value": "low", "description": "cosmetic" }, { "value": "high" },
    ] }]);
    let described_boolean = json!([{ "name": "ok", "type": "boolean", "options": [
        { "value": true, "description": "it passed" },
    ] }]);
    for good in [score.clone(), described, described_boolean] {
        assert!(
            validate_signal_input(&mut fields_input(good.clone())).is_ok(),
            "{good} must be accepted"
        );
    }

    let explained_score = json!([{ "name": "q", "type": "score", "options": [
        { "description": "bad", "explain": true }, { "description": "good" },
    ] }]);
    let explained_enum = json!([{ "name": "level", "type": "enum", "options": [
        { "value": "low" }, { "value": "high", "explain": true },
    ] }]);
    let explained_boolean = json!([{ "name": "ok", "type": "boolean", "options": [{ "value": false, "explain": true }] }]);
    let many: Vec<Value> = (0..=fields::MAX_FIELDS)
        .map(|i| json!({ "name": format!("f{i}"), "type": "string" }))
        .collect();
    for bad in [
        json!([]),
        json!([{ "name": "1st", "type": "string" }]),
        json!([{ "name": "ok_explanation", "type": "string" }]),
        explained_score,
        explained_enum,
        explained_boolean,
        Value::Array(many),
    ] {
        assert!(
            validate_signal_input(&mut fields_input(bad.clone())).is_err(),
            "{bad} must be rejected"
        );
    }
}

#[test]
fn fields_travel_keyed_by_name_in_order() {
    let wire = json!({
        "severity": { "type": "enum", "options": [{ "value": "low" }, { "value": "high" }] },
        "metadata.reason": { "type": "string", "description": "why" },
    });
    let input: SignalInput =
        serde_json::from_value(json!({ "name": "s", "prompt": "p", "fields": wire })).unwrap();
    let fields = input.fields.unwrap();
    let names: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["severity", "metadata.reason"]);
    let shown = fields::by_name::to_value(&fields);
    assert_eq!(shown, wire);
    let keys: Vec<&String> = shown.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["severity", "metadata.reason"]);

    let list = json!({ "name": "s", "prompt": "p", "fields": [{ "name": "a", "type": "string" }] });
    assert!(serde_json::from_value::<SignalInput>(list).is_err());

    let version = SignalVersionResponse::from(SignalVersionRow {
        version: 2,
        definition: json!({
            "prompt": "p",
            "structuredOutputSchema": { "type": "object" },
            "fields": serde_json::to_value(&fields).unwrap(),
        }),
        created_at: chrono::Utc::now(),
    });
    assert_eq!(version.definition["fields"], wire);
    assert!(version.definition.get("structuredOutputSchema").is_none());
}

#[test]
fn omitted_patch_fields_are_left_alone() {
    let absent: UpdateSignalInput = serde_json::from_value(json!({ "prompt": "x" })).unwrap();
    assert!(absent.name.is_none());
    assert_eq!(absent.sample_rate, None);
    assert!(absent.trigger.is_none());
    assert!(absent.filters.is_none());

    let nulls: UpdateSignalInput = serde_json::from_value(
        json!({ "sampleRate": null, "trigger": null, "fields": null, "structuredOutput": null }),
    )
    .unwrap();
    assert!(nulls.fields.is_none() && nulls.structured_output.is_none());
    assert_eq!(
        nulls.sample_rate,
        Some(None),
        "sampleRate null clears; trigger null still means omit"
    );
    assert!(nulls.trigger.is_none());

    let set: UpdateSignalInput = serde_json::from_value(json!({ "sampleRate": 40 })).unwrap();
    assert_eq!(set.sample_rate, Some(Some(40)));
}

#[test]
fn trigger_patch_is_empty_only_when_nothing_is_set() {
    assert!(TriggerPatch::default().is_empty());
    assert!(
        !TriggerPatch {
            filters: Some(json!([])),
            ..Default::default()
        }
        .is_empty(),
        "clearing filters must still write"
    );
}

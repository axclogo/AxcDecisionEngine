//! Focused host catalog tests. These exercise the public API's diagnostics,
//! editor totals and catalog/context assembly without relying on fixture data.

use axc_decision_engine::{
    default_max_lag, detect_dependency_cycles, validate_context, validate_host, variable_available,
};
use serde_json::{Value, json};
use std::fs;

fn validate_variable(def: &Value, host: &Value, variables: &Value) -> Vec<Value> {
    axc_decision_engine::validate_variable(def, host, variables).unwrap()
}
fn build_catalog(host: &Value, variables: &Value, event: &str, earlier: &[String]) -> Value {
    axc_decision_engine::build_catalog(host, variables, event, earlier).unwrap()
}

fn host() -> Value {
    serde_json::from_str(
        &fs::read_to_string(format!(
            "{}/../../fixtures/host.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap()
}

fn has(issues: &[Value], code: &str, path: Value) -> bool {
    issues
        .iter()
        .any(|issue| issue["code"] == code && issue["path"] == path)
}

fn field(name: &str, data_type: &str) -> Value {
    json!({"label": name, "dataType": data_type})
}

fn expression(code: &str, text: &str) -> Value {
    json!({
        "version": 1, "code": code, "name": code, "description": "",
        "kind": "expression",
        "spec": {"event": "publish", "expression": text, "outputType": "number",
                 "onError": {"mode": "fail"}, "tests": [{"inputs": {"amount": 10}, "expected": 5}]}
    })
}

fn script(code: &str, reference: &str) -> Value {
    json!({
        "version": 1, "code": code, "name": code, "description": "",
        "kind": "script",
        "spec": {"inputs": [{"name": "in_value", "ref": reference}],
                 "code": "function run(input) { return input.in_value; }",
                 "outputType": "number", "onError": {"mode": "fail"},
                 "timeoutMs": 100,
                 "tests": [{"inputs": {"in_value": 10}, "expected": 5}]}
    })
}

#[test]
fn valid_host_and_required_top_level_keys() {
    assert!(validate_host(&host()).is_empty());
    let missing = validate_host(&json!({}));
    for key in [
        "protocolVersion",
        "timezone",
        "fields",
        "events",
        "aggregations",
        "providers",
        "expression",
        "channels",
        "decisionLevels",
        "labelRule",
    ] {
        assert!(has(&missing, "required", json!([key])), "missing {key}");
    }
    assert!(validate_host(&Value::Null)[0]["path"] == json!([]));
    assert!(has(
        &validate_host(&json!({"extra": true})),
        "unknownKey",
        json!(["extra"])
    ));
    let mut wrong = host();
    wrong["protocolVersion"] = json!(2);
    wrong["timezone"] = json!("Not/AZone");
    assert!(has(
        &validate_host(&wrong),
        "type",
        json!(["protocolVersion"])
    ));
    assert!(has(&validate_host(&wrong), "type", json!(["timezone"])));
    wrong["protocolVersion"] = json!("1");
    wrong["timezone"] = json!(false);
    assert_eq!(
        validate_host(&wrong)
            .iter()
            .filter(|i| i["code"] == "type")
            .count(),
        2
    );
}

#[test]
fn malformed_top_level_sections_and_nested_values() {
    let mut host = host();
    for key in [
        "fields",
        "events",
        "aggregations",
        "providers",
        "expression",
        "channels",
        "decisionLevels",
        "labelRule",
    ] {
        host[key] = json!(false);
        assert!(has(&validate_host(&host), "type", json!([key])), "{key}");
        host = self::host();
    }
    let mut host = self::host();
    host["fields"]["broken"] = json!(null);
    host["events"]["broken"] = json!(null);
    host["aggregations"]["broken"] = json!(null);
    host["providers"]["broken"] = json!(null);
    host["channels"] = json!([null]);
    host["decisionLevels"] = json!([null]);
    let issues = validate_host(&host);
    for path in [
        json!(["fields", "broken"]),
        json!(["events", "broken"]),
        json!(["providers", "broken"]),
        json!(["channels", 0]),
        json!(["decisionLevels", 0]),
    ] {
        assert!(has(&issues, "type", path), "{issues:?}");
    }
    assert!(has(
        &issues,
        "unknownAggregation",
        json!(["aggregations", "broken"])
    ));
}

#[test]
fn field_names_types_and_options_diagnostics() {
    let mut host = self::host();
    host["fields"] = json!({
        "engine.bad": {"label": "x", "dataType": "string"},
        "plugin.bad": {"label": "x", "dataType": "string"},
        "in": {"label": "x", "dataType": "string"},
        "ok.in": {"label": "x", "dataType": "string"},
        "bad-name": {"label": "x", "dataType": "string"},
        "a": {"label": "x", "dataType": "string"},
        "a.child": {"label": "x", "dataType": "string"},
        "enum_no_options": {"label": "x", "dataType": "enum"},
        "enum_bad_options": {"label": "x", "dataType": "enum", "options": ["", "a", "a", 2]},
        "string_bad_options": {"label": "x", "dataType": "string", "options": false},
        "unknown_descriptor": {"label": 1, "dataType": "object", "extra": true},
        "missing_label": {"dataType": "number"},
        "missing_type": {"label": "x"},
        "not_object": 3
    });
    let long_name = "x".repeat(65);
    host["fields"][&long_name] = field("long", "string");
    let issues = validate_host(&host);
    assert!(has(&issues, "tooLong", json!(["fields", long_name])));
    for name in ["engine.bad", "plugin.bad"] {
        assert!(has(&issues, "reservedPrefix", json!(["fields", name])));
    }
    for name in ["in", "ok.in"] {
        assert!(has(&issues, "reservedWord", json!(["fields", name])));
    }
    let name = "bad-name";
    assert!(
        has(&issues, "pattern", json!(["fields", name])),
        "pattern {name}: {issues:?}"
    );
    assert!(has(
        &issues,
        "namePrefixConflict",
        json!(["fields", "a.child"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["fields", "enum_no_options", "options"])
    ));
    assert!(has(
        &issues,
        "duplicate",
        json!(["fields", "enum_bad_options", "options"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["fields", "string_bad_options", "options"])
    ));
    assert!(has(
        &issues,
        "unknownKey",
        json!(["fields", "unknown_descriptor", "extra"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["fields", "unknown_descriptor", "dataType"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["fields", "unknown_descriptor", "label"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["fields", "missing_label", "label"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["fields", "missing_type", "dataType"])
    ));
}

#[test]
fn events_check_labels_known_fields_and_duplicates() {
    let mut host = self::host();
    host["events"] = json!({
        "empty": {},
        "bad_label": {"label": 1, "fields": []},
        "bad_fields": {"label": "x", "fields": false},
        "unknowns": {"label": "x", "fields": ["ghost", 1, "ghost"]},
        "extra": {"label": "x", "fields": [], "extra": 1}
    });
    let issues = validate_host(&host);
    for key in ["label", "fields"] {
        assert!(has(&issues, "required", json!(["events", "empty", key])));
    }
    assert!(has(
        &issues,
        "unknownField",
        json!(["events", "unknowns", "fields", 0])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["events", "unknowns", "fields", 1])
    ));
    assert!(has(
        &issues,
        "duplicate",
        json!(["events", "unknowns", "fields"])
    ));
    assert!(has(
        &issues,
        "unknownKey",
        json!(["events", "extra", "extra"])
    ));
}

#[test]
fn aggregation_validation_covers_target_types_outputs_and_top_n() {
    let mut host = self::host();
    host["aggregations"] = json!({
        "mystery": {"label": "x", "targetTypes": null, "unbounded": false, "output": "number"},
        "count": {"label": 1, "targetTypes": ["number"], "unbounded": 1, "output": "bad", "extra": 0},
        "sum": {"label": "sum", "targetTypes": ["number", "number"], "unbounded": true, "output": "number"},
        "distinct": {"label": "d", "targetTypes": ["boolean"], "unbounded": true, "output": "number"},
        "last": {"label": "l", "targetTypes": ["array"], "unbounded": true, "output": "target"},
        "top_n": {"label": "t", "targetTypes": ["number"], "unbounded": true, "output": "array", "topN": {"min": 5, "max": 2}},
        "no_targets": {"label": "n"},
        "bad_targets": {"label": "n", "targetTypes": false, "unbounded": true, "output": "number"},
        "bad_top": {"label": "n", "targetTypes": null, "unbounded": true, "output": "number", "topN": null}
    });
    let issues = validate_host(&host);
    assert!(has(
        &issues,
        "unknownAggregation",
        json!(["aggregations", "mystery"])
    ));
    assert!(has(
        &issues,
        "targetType",
        json!(["aggregations", "top_n", "targetTypes"])
    ));
    assert!(has(
        &issues,
        "targetType",
        json!(["aggregations", "last", "targetTypes"])
    ));
    assert!(has(
        &issues,
        "duplicate",
        json!(["aggregations", "sum", "targetTypes"])
    ));
    assert!(has(
        &issues,
        "outOfRange",
        json!(["aggregations", "top_n", "topN"])
    ));
    assert!(has(
        &issues,
        "unknownAggregation",
        json!(["aggregations", "no_targets"])
    ));
    assert!(has(
        &issues,
        "unknownAggregation",
        json!(["aggregations", "bad_targets"])
    ));
    assert!(has(
        &issues,
        "unknownAggregation",
        json!(["aggregations", "bad_top"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["aggregations", "count", "output"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["aggregations", "count", "unbounded"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["aggregations", "count", "label"])
    ));

    let mut host = self::host();
    host["aggregations"]["top_n"]
        .as_object_mut()
        .unwrap()
        .remove("topN");
    assert!(has(
        &validate_host(&host),
        "required",
        json!(["aggregations", "top_n", "topN"])
    ));
    host["aggregations"]["top_n"]["topN"] = json!({"min": 1});
    assert!(has(
        &validate_host(&host),
        "required",
        json!(["aggregations", "top_n", "topN", "max"])
    ));
    host["aggregations"]["top_n"]["topN"] = json!({"min": "x", "max": 1});
    assert!(has(
        &validate_host(&host),
        "type",
        json!(["aggregations", "top_n", "topN", "min"])
    ));
}

#[test]
fn provider_config_and_output_descriptor_validation() {
    let mut host = self::host();
    host["providers"] = json!({
        "direct": {"label": "x", "config": [], "outputType": {"type": "enum", "options": ["a", "a", ""]}},
        "no_config": {"label": "x", "outputType": {"type": "string"}},
        "bad": {"label": 1, "config": false, "outputType": false},
        "by_key": {"label": "x", "config": [{"key": "source", "label": "Source", "options": ["a"]}],
            "outputType": {"byConfigKey": "source", "map": {"a": {"type": "number"}}, "default": {"type": "string"}}},
        "unknown_key": {"label": "x", "outputType": {"byConfigKey": "missing", "map": {}, "default": {"type": "boolean"}}},
        "bad_mapping": {"label": "x", "outputType": {"byConfigKey": "source", "map": false, "default": {"type": "date"}}},
        "missing_mapping": {"label": "x", "outputType": {"byConfigKey": "source"}}
    });
    let issues = validate_host(&host);
    assert!(!has(
        &issues,
        "required",
        json!(["providers", "direct", "config"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["providers", "no_config", "config"])
    ));
    assert!(has(&issues, "type", json!(["providers", "bad", "config"])));
    assert!(has(&issues, "type", json!(["providers", "bad", "label"])));
    assert!(has(
        &issues,
        "type",
        json!(["providers", "bad", "outputType"])
    ));
    assert!(has(
        &issues,
        "providerConfig",
        json!(["providers", "unknown_key", "outputType", "byConfigKey"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["providers", "bad_mapping", "outputType", "map"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["providers", "missing_mapping", "outputType", "map"])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["providers", "missing_mapping", "outputType", "default"])
    ));

    let mut host = self::host();
    host["providers"]["risk_list"]["config"] = json!([
        null, {}, {"key": 1, "label": 2, "options": false},
        {"key": "source", "label": "x", "options": []},
        {"key": "source", "label": "x", "options": ["a", "a", 1]},
        {"key": "other", "label": "x", "options": ["b"], "extra": 1}
    ]);
    let issues = validate_host(&host);
    assert!(has(
        &issues,
        "duplicate",
        json!(["providers", "risk_list", "config"])
    ));
    assert!(has(
        &issues,
        "outOfRange",
        json!(["providers", "risk_list", "config", 3, "options"])
    ));
    assert!(has(
        &issues,
        "duplicate",
        json!(["providers", "risk_list", "config", 4, "options"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["providers", "risk_list", "config", 0])
    ));
    assert!(has(
        &issues,
        "required",
        json!(["providers", "risk_list", "config", 1, "key"])
    ));
    assert!(has(
        &issues,
        "type",
        json!(["providers", "risk_list", "config", 2, "key"])
    ));
    assert!(has(
        &issues,
        "unknownKey",
        json!(["providers", "risk_list", "config", 5, "extra"])
    ));
}

#[test]
fn expression_channels_levels_and_label_rule_diagnostics() {
    let mut host = self::host();
    host["expression"] = json!({"functions": ["a", 1, "a"], "methods": false, "extra": 1});
    host["channels"] = json!([
        {"id": "a", "label": "A", "lag": {"count": 1, "unit": "bad"}},
        {"id": "a", "label": "B", "lag": {"count": 0, "unit": "day"}},
        {"id": 1, "label": 2}, {}, {"id": "c", "label": "C", "lag": {"unit": "day"}}
    ]);
    host["decisionLevels"] = json!([
        {"id": "bad", "label": "Bad"}, {"id": "BAD", "label": 1},
        {"id": "BAD", "label": "dup"}, {"id": 1}, {}, null
    ]);
    host["labelRule"] = json!({"pattern": "[", "maxLength": -1, "maxCount": false, "extra": 1});
    let issues = validate_host(&host);
    for (code, path) in [
        ("duplicate", json!(["expression", "functions"])),
        ("type", json!(["expression", "methods"])),
        ("unknownKey", json!(["expression", "extra"])),
        ("outOfRange", json!(["channels", 1, "lag", "count"])),
        ("unknownUnit", json!(["channels", 0, "lag", "unit"])),
        ("duplicate", json!(["channels"])),
        ("pattern", json!(["decisionLevels", 0, "id"])),
        ("duplicate", json!(["decisionLevels"])),
        ("pattern", json!(["labelRule", "pattern"])),
        ("outOfRange", json!(["labelRule", "maxLength"])),
        ("type", json!(["labelRule", "maxCount"])),
        ("unknownKey", json!(["labelRule", "extra"])),
        ("required", json!(["channels", 3, "id"])),
        ("required", json!(["decisionLevels", 4, "label"])),
        ("required", json!(["channels", 4, "lag", "count"])),
    ] {
        assert!(
            has(&issues, code, path.clone()),
            "missing {code} {path}: {issues:?}"
        );
    }

    let mut host = self::host();
    host["channels"][0]["lag"] = json!({"count": 1});
    host["labelRule"] = json!({"pattern": false, "maxLength": 1});
    let issues = validate_host(&host);
    assert!(has(
        &issues,
        "required",
        json!(["channels", 0, "lag", "unit"])
    ));
    assert!(has(&issues, "type", json!(["labelRule", "pattern"])));
    assert!(has(&issues, "required", json!(["labelRule", "maxCount"])));
}

#[test]
fn context_rejects_invalid_hosts_and_definitions() {
    let error = validate_context(&json!({}), &json!([])).unwrap_err();
    assert_eq!(error.code, "hostInvalid");
    assert_eq!(error.kind, "engineInput");
    assert!(error.detail.contains("protocolVersion"));
    assert_eq!(
        validate_context(&host(), &json!({})).unwrap_err().code,
        "definitionsInvalid"
    );
    assert_eq!(
        validate_context(&host(), &json!({})).unwrap_err().detail,
        "variables must be an array"
    );
    let duplicate = json!([expression("same", "amount"), expression("same", "amount")]);
    let error = validate_context(&host(), &duplicate).unwrap_err();
    assert_eq!(error.code, "definitionsInvalid");
    assert!(error.detail.contains("duplicate"));
    let invalid = json!([{"code": "not_valid"}, null]);
    assert!(validate_context(&host(), &invalid).is_err());
    let context = validate_context(&host(), &json!([expression("good", "amount")])).unwrap();
    assert_eq!(context.variables.len(), 1);
}

#[test]
fn dependency_cycles_are_canonical_unique_and_self_cycles_included() {
    assert!(detect_dependency_cycles(&host(), &json!({})).is_empty());
    let variables = json!([
        expression("alpha", "beta + 1"),
        expression("beta", "gamma + 1"),
        expression("gamma", "alpha + 1"),
        expression("self_ref", "self_ref + 1"),
        expression("tail", "alpha + missing_node"),
        {"code": 1, "kind": "expression", "spec": {"expression": "amount"}}
    ]);
    let issues = detect_dependency_cycles(&host(), &variables);
    let cycles: Vec<_> = issues
        .iter()
        .map(|i| i["params"]["cycle"].as_str().unwrap())
        .collect();
    assert_eq!(cycles, vec!["alpha>beta>gamma>alpha", "self_ref>self_ref"]);
    assert!(has(
        &issues,
        "dependencyCycle",
        json!(["variables", "alpha"])
    ));
    assert!(has(
        &issues,
        "dependencyCycle",
        json!(["variables", "self_ref"])
    ));
    assert!(detect_dependency_cycles(&host(), &json!([expression("tail", "ghost")])).is_empty());
    // Multiple variables sharing the same dependency do not duplicate graph edges.
    let shared = json!([
        expression("alpha", "base + 1"),
        expression("beta", "base + 1"),
        expression("base", "amount")
    ]);
    assert!(detect_dependency_cycles(&host(), &shared).is_empty());
}

#[test]
fn catalog_filters_unknown_fields_and_includes_variable_outputs() {
    let variables = json!([
        expression("computed", "amount"),
        {"version": 1, "code": "enum_var", "name": "Enum result", "description": "",
         "kind": "lookup", "spec": {"provider": "risk_list", "config": {"source": "manual"},
         "key": "id", "onMissing": {"mode": "fail"}}},
        {"version": 1, "code": "trend_var", "name": "Trend", "description": "",
         "kind": "trend", "spec": {"scope": {"events": ["publish"], "precondition": null,
         "groupBy": ["user_id"], "function": "count"}, "algorithm": "mom",
         "thresholds": {"up": 1, "down": 1}, "minTotal": 0,
         "maxLag": {"count": 1, "unit": "day"}, "period": {"count": 1, "unit": "month"}}}
    ]);
    let catalog = build_catalog(
        &host(),
        &variables,
        "publish",
        &["first".to_owned(), "second".to_owned()],
    );
    assert!(
        catalog["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "computed")
    );
    assert!(
        catalog["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "enum_var" && f["label"] == "Enum result")
    );
    assert!(
        catalog["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["name"] == "trend_var.value" && f["dataType"] == "number")
    );
    assert!(
        catalog["fields"].as_array().unwrap().iter().any(
            |f| f["name"] == "trend_var.category" && f["values"].as_array().unwrap().len() == 4
        )
    );
    assert_eq!(
        catalog["fields"].as_array().unwrap().last().unwrap()["name"],
        "engine.hit_strategies"
    );
    assert_eq!(
        catalog["fields"].as_array().unwrap().last().unwrap()["values"][1]["value"],
        "second"
    );
    let unknown = build_catalog(&host(), &variables, "missing", &[]);
    assert_eq!(unknown["fields"].as_array().unwrap().len(), 1);
    let mut malformed = self::host();
    malformed["events"]["publish"]["fields"] = json!(["id", 1, "ghost"]);
    assert_eq!(
        axc_decision_engine::build_catalog(&malformed, &json!([]), "publish", &[])
            .unwrap_err()
            .code,
        "hostInvalid"
    );
    assert_eq!(
        axc_decision_engine::build_catalog(&host(), &json!(false), "publish", &[])
            .unwrap_err()
            .code,
        "definitionsInvalid"
    );
    // Invalid output types are rejected rather than making catalog assembly panic.
    let bad_output = expression("bad", "amount");
    let mut bad_output = bad_output;
    bad_output["spec"]["outputType"] = json!("object");
    assert!(
        axc_decision_engine::build_catalog(&host(), &json!([bad_output]), "publish", &[]).is_err()
    );
}

#[test]
fn variable_availability_handles_partial_edits_scopes_and_dependencies() {
    let mut variables = json!([
        expression("event_only", "amount"),
        {"version": 1, "code": "aggregate_any", "name": "Aggregate", "description": "",
         "kind": "aggregate", "spec": {"events": ["publish", "login"], "precondition": null,
         "groupBy": ["user_id"], "function": "count", "window": {"type": "current", "count": 1, "unit": "day"},
         "maxLag": {"count": 1, "unit": "hour"}}},
        script("script_ok", "amount"),
        script("script_missing", "ghost"),
        expression("depends_on_script", "script_ok + 1"),
        expression("depends_on_missing", "other_event + 1"),
        expression("self_ref", "self_ref + 1"),
        expression("other_event", "amount")
    ]);
    variables[7]["spec"]["event"] = json!("login");
    for (code, event, expected) in [
        ("event_only", "publish", true),
        ("event_only", "login", false),
        ("event_only", "missing", false),
        ("aggregate_any", "login", true),
        ("aggregate_any", "missing", false),
        ("script_ok", "publish", true),
        ("script_missing", "publish", false),
        ("depends_on_script", "publish", true),
        ("depends_on_missing", "publish", false),
        ("self_ref", "publish", false),
        ("other_event", "publish", false),
        ("other_event", "login", false),
        ("no_such_code", "publish", false),
    ] {
        assert_eq!(
            variable_available(&host(), &variables, code, event),
            expected,
            "{code}@{event}"
        );
    }
    for (partial, code) in [
        (json!(null), "missing"),
        (json!({}), "missing"),
        (json!({"code": 1}), "missing"),
        (json!({"code": "bad_code", "kind": "lookup"}), "bad_code"),
    ] {
        assert!(!variable_available(
            &host(),
            &json!([partial]),
            code,
            "publish"
        ));
    }
    assert!(!variable_available(&host(), &json!({}), "x", "publish"));
    let valid = expression("valid", "amount");
    assert!(validate_variable(&valid, &host(), &json!([valid.clone()])).is_empty());
}

#[test]
fn lookup_default_values_check_all_descriptor_kinds() {
    for (descriptor, valid, invalid) in [
        (json!({"type": "string"}), json!("ok"), json!(1)),
        (json!({"type": "number"}), json!(1.5), json!("1")),
        (json!({"type": "boolean"}), json!(true), json!(1)),
        (json!({"type": "array"}), json!(["a", "b"]), json!(["a", 1])),
        (
            json!({"type": "enum", "options": ["a", "b"]}),
            json!("a"),
            json!("c"),
        ),
        (
            json!({"type": "date"}),
            json!("2024-02-29"),
            json!("2023-02-29"),
        ),
        (
            json!({"type": "datetime"}),
            json!("2024-01-01T00:00:00Z"),
            json!("not-a-date"),
        ),
    ] {
        let mut host = self::host();
        host["providers"]["risk_list"]["outputType"] = descriptor;
        for (value, expected_valid) in [(valid, true), (invalid, false)] {
            let def = json!({
                "version": 1, "code": "lookup_default", "name": "Lookup default", "description": "",
                "kind": "lookup", "spec": {"provider": "risk_list", "config": {"source": "manual"},
                "key": "id", "onMissing": {"mode": "default", "value": value}}
            });
            assert_eq!(
                validate_variable(&def, &host, &json!([def.clone()])).is_empty(),
                expected_valid,
                "{value} against {}",
                host["providers"]["risk_list"]["outputType"]
            );
        }
    }
    let mut host = self::host();
    host["providers"]["risk_list"]["outputType"] = json!({"type": "enum"});
    assert!(has(
        &validate_host(&host),
        "required",
        json!(["providers", "risk_list", "outputType", "options"])
    ));
    host["providers"]["risk_list"]["outputType"] = json!({});
    assert!(has(
        &validate_host(&host),
        "required",
        json!(["providers", "risk_list", "outputType", "type"])
    ));
}

#[test]
fn default_max_lag_covers_all_units_and_incomplete_definitions() {
    assert_eq!(default_max_lag(&json!({})), None);
    assert_eq!(default_max_lag(&json!({"kind": "lookup"})), None);
    for (kind, spec, expected) in [
        (
            "aggregate",
            json!({"window": {"type": "current", "unit": "day"}}),
            json!({"count": 2, "unit": "hour"}),
        ),
        (
            "aggregate",
            json!({"window": {"type": "near", "count": 1, "unit": "week"}}),
            json!({"count": 16, "unit": "hour"}),
        ),
        (
            "trend",
            json!({"algorithm": "mom", "period": {"count": 1, "unit": "month"}}),
            json!({"count": 3, "unit": "day"}),
        ),
        (
            "trend",
            json!({"algorithm": "yoy", "period": {"count": 1, "unit": "year"}}),
            json!({"count": 5, "unit": "week"}),
        ),
        (
            "trend",
            json!({"algorithm": "half", "interval": {"count": 10, "unit": "second"}}),
            json!({"count": 1, "unit": "second"}),
        ),
        (
            "trend",
            json!({"algorithm": "slope", "interval": {"count": 1, "unit": "hour"}}),
            json!({"count": 6, "unit": "minute"}),
        ),
        (
            "trend",
            json!({"algorithm": "streak", "interval": {"count": 1, "unit": "day"}}),
            json!({"count": 2, "unit": "hour"}),
        ),
    ] {
        assert_eq!(
            default_max_lag(&json!({"kind": kind, "spec": spec})),
            Some(expected)
        );
    }
    for def in [
        json!({"kind": "aggregate", "spec": {"window": {"type": "bad"}}}),
        json!({"kind": "aggregate", "spec": {"window": {"type": "current", "unit": "bad"}}}),
        json!({"kind": "trend", "spec": {"algorithm": "bad"}}),
        json!({"kind": "aggregate", "spec": {"window": {"type": "near", "count": 1, "unit": "second"}}}),
    ] {
        assert_eq!(default_max_lag(&def), None);
    }
}

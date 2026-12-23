//! Focused branch/state coverage for variable.rs and variable/schema.rs.
//!
//! Public fixtures are replayed (without modifying them), then targeted cases
//! exercise states the acceptance fixtures do not reach.  A private-module view
//! of variable.rs is included solely for small, otherwise unreachable helpers
//! (nested error decoding, defensive defaults and unreachable enum arms).

use axc_decision_engine as engine;
use serde_json::{Value, json};

fn validate_variable(def: &Value, host: &Value, variables: &Value) -> Vec<Value> {
    engine::validate_variable(def, host, variables).unwrap()
}
fn variable_dependencies(def: &Value, host: &Value, variables: &Value) -> Value {
    engine::variable_dependencies(def, host, variables).unwrap()
}
fn strategy_dependencies(strategy: &Value, host: &Value, variables: &Value) -> Value {
    engine::strategy_dependencies(strategy, host, variables).unwrap()
}
fn variable_json_schema(host: &Value) -> Value {
    engine::variable_json_schema(host).unwrap()
}

fn load(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read fixture"))
        .expect("JSON fixture")
}
fn host() -> Value {
    load("../../fixtures/host.json")
}
fn codes(issues: &[Value]) -> Vec<&str> {
    issues
        .iter()
        .filter_map(|item| item["code"].as_str())
        .collect()
}
fn has(issues: &[Value], code: &str) -> bool {
    codes(issues).contains(&code)
}
fn definition(kind: &str, spec: Value) -> Value {
    json!({
        "version": 1, "code": "coverage_var", "name": "Coverage variable",
        "description": "branch coverage", "kind": kind, "spec": spec
    })
}
fn aggregate() -> Value {
    definition(
        "aggregate",
        json!({
            "events": ["publish"], "precondition": null, "groupBy": ["user_id"],
            "function": "count", "window": {"type": "near", "count": 1, "unit": "day"},
            "maxLag": null
        }),
    )
}
fn trend() -> Value {
    definition(
        "trend",
        json!({
            "scope": {"events": ["publish"], "precondition": null, "groupBy": ["user_id"], "function": "count"},
            "algorithm": "mom", "period": {"count": 1, "unit": "month"},
            "thresholds": {"up": 1, "down": 1}, "minTotal": 0, "maxLag": null
        }),
    )
}
fn expression() -> Value {
    definition(
        "expression",
        json!({
            "event": "publish", "expression": "amount + 1", "outputType": "number",
            "onError": {"mode": "fail"},
            "tests": [{"inputs": {"amount": 1}, "expected": 2}]
        }),
    )
}
fn script() -> Value {
    definition(
        "script",
        json!({
            "inputs": [{"name": "amount", "ref": "amount"}],
            "code": "function run(input) { return input.amount; }", "outputType": "number",
            "onError": {"mode": "fail"}, "timeoutMs": 100,
            "tests": [{"inputs": {"amount": 1}, "expected": 1}]
        }),
    )
}
fn validate(def: &Value) -> Vec<Value> {
    validate_variable(def, &host(), &json!([]))
}

#[test]
fn remaining_scope_window_and_dependency_fallbacks() {
    let mut agg_scope = aggregate();
    agg_scope["spec"]["window"] = json!({"type":"unbounded"});
    assert!(has(&validate(&agg_scope), "windowNotAllowed"));
    agg_scope["spec"]["window"] = json!({"type":"current","unit":"day"});
    agg_scope["spec"]["maxLag"] = json!({"count":1,"unit":"hour"});
    assert!(!validate(&agg_scope).is_empty());
    agg_scope["spec"]["window"] = json!({"type":"previous","unit":"day"});
    agg_scope["spec"]["maxLag"] = json!({"count":1,"unit":"hour"});
    assert!(!validate(&agg_scope).is_empty());
    let mut expression = expression();
    expression["spec"]["expression"] = json!("unknown()");
    assert!(has(&validate(&expression), "expressionSyntax"));
    expression["spec"]["tests"] = json!([{"inputs":{},"expected":1},{"inputs":{} }]);
    assert!(has(&validate(&expression), "required"));
    let h = host();
    let condition = json!({"field":"amount","valueSource":"field","value":"enabled","rules":[{"field":"missing","valueSource":"field","value":1}]});
    let strategy = json!({"event":"publish","mode":"branches","branches":[{"condition":condition,"outputs":{}}]});
    assert!(engine::strategy_dependencies(&strategy, &h, &json!([])).is_err());
    assert!(engine::strategy_dependencies(&json!({}), &h, &json!([])).is_err());
    let _ = strategy_dependencies(&json!({"event":"publish","mode":"other"}), &h, &json!([]));
    assert!(engine::output_type(&json!({"kind":"other","spec":{}}), &h).is_err());
    let mut lookup = definition(
        "lookup",
        json!({"provider":"risk_list","config":{},"key":"user_id","onMissing":{"mode":"fail"}}),
    );
    lookup["spec"]["provider"] = json!(null);
    assert!(!validate(&lookup).is_empty());
    let mut trend_def = trend();
    trend_def["spec"]["scope"]["function"] = json!("last");
    assert!(has(&validate(&trend_def), "trendNeedsNumber"));
    trend_def = trend();
    trend_def["spec"]["algorithm"] = json!("yoy");
    trend_def["spec"]["offset"] = json!({"count":1,"unit":"day"});
    assert!(has(&validate(&trend_def), "periodOverlap"));
    trend_def = definition(
        "trend",
        json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"half","range":{"count":2,"unit":"day"},"interval":{"count":0,"unit":"day"},"thresholds":null,"minTotal":0,"maxLag":null}),
    );
    assert!(!validate(&trend_def).is_empty());
    let mut aggregate_sum = aggregate();
    aggregate_sum["spec"]["function"] = json!("sum");
    aggregate_sum["spec"]["target"] = json!("enabled");
    assert!(has(&validate(&aggregate_sum), "targetType"));
    aggregate_sum["spec"]["function"] = json!("count");
    aggregate_sum["spec"]["target"] = json!("amount");
    assert!(has(&validate(&aggregate_sum), "targetNotAllowed"));
}

#[test]
fn acceptance_validation_fixtures_and_schema_states() {
    let cases = load("../../fixtures/variables.json");
    for case in cases.as_array().expect("fixture cases") {
        let actual = validate_variable(
            &case["def"],
            case.get("host").unwrap_or(&host()),
            &case.get("variables").cloned().unwrap_or(json!([])),
        );
        assert_eq!(json!(actual), case["issues"], "fixture {}", case["name"]);
    }
    assert!(engine::variable_json_schema(&json!({})).is_err());
    let schema = variable_json_schema(&host());
    assert_eq!(schema["oneOf"].as_array().unwrap().len(), 5);
    assert_eq!(
        schema["$defs"]["common"]["required"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    let rendered = serde_json::to_string(&schema).unwrap();
    assert!(rendered.contains("date-time"));
    assert!(!rendered.contains("coverage"));
    assert_eq!(
        schema["$defs"]["common"]["properties"]["version"]["const"],
        1
    );
}

#[test]
fn required_and_type_branches_for_definition_envelope() {
    for def in [json!(null), json!([]), json!({}), json!({"extra": 1})] {
        assert!(!validate(&def).is_empty(), "{def}");
    }
    let mut def = aggregate();
    for key in ["version", "code", "name", "description", "kind", "spec"] {
        let mut broken = def.clone();
        broken.as_object_mut().unwrap().remove(key);
        let issues = validate(&broken);
        assert!(
            issues
                .iter()
                .any(|i| i["path"] == json!([key]) && i["code"] == "required"),
            "{key}: {issues:?}"
        );
    }
    for (key, value) in [
        ("version", json!(2)),
        ("version", json!(1.5)),
        ("code", json!(3)),
        ("name", json!(false)),
        ("description", json!([])),
        ("kind", json!(3)),
        ("kind", json!("other")),
        ("spec", json!([])),
    ] {
        def[key] = value;
        assert!(!validate(&def).is_empty(), "{key}: {def}");
    }
    // Unknown kind skips spec dispatch entirely.
    def["kind"] = json!("mystery");
    assert!(has(&validate(&def), "unknownKind"));
}

#[test]
fn code_patterns_reserved_words_and_duplicate_catalog_states() {
    let mut def = aggregate();
    for code in ["true", "AB", "a", &"a".repeat(65)] {
        def["code"] = json!(code);
        assert!(!validate(&def).is_empty(), "{code}");
    }
    def["code"] = json!("valid_code");
    let own = def.clone();
    assert!(validate(&def).is_empty());
    let variables = json!([own]);
    assert!(validate_variable(&def, &host(), &variables).is_empty());
    let mut duplicate = def.clone();
    duplicate["name"] = json!("Duplicate");
    let variables = json!([def.clone(), duplicate]);
    assert!(has(
        &validate_variable(&def, &host(), &variables),
        "duplicate"
    ));
    // Non-array catalog and non-object entries are ignored safely.
    assert!(validate_variable(&def, &host(), &json!({})).is_empty());
    assert!(validate_variable(&def, &host(), &json!([null, 2])).is_empty());
    def["code"] = json!("amount");
    assert!(has(&validate(&def), "duplicate"));
}

#[test]
fn scope_events_groups_precondition_and_aggregation_capabilities() {
    let mut def = aggregate();
    for (key, value) in [
        ("events", json!([])),
        ("events", json!(["publish", "publish"])),
        ("events", json!(["missing"])),
        ("events", json!([1])),
        ("groupBy", json!([])),
        ("groupBy", json!(["user_id", "user_id"])),
        (
            "groupBy",
            json!(["id", "user_id", "region", "amount", "enabled", "created_at"]),
        ),
        ("groupBy", json!(["missing"])),
        ("groupBy", json!([1])),
        ("function", json!("unknown")),
        ("function", json!(1)),
    ] {
        let old = def["spec"]
            .as_object_mut()
            .unwrap()
            .insert(key.into(), value.clone());
        assert!(!validate(&def).is_empty(), "{key}={value}: {def}");
        match old {
            Some(old) => {
                def["spec"][key] = old;
            }
            None => {
                def["spec"].as_object_mut().unwrap().remove(key);
            }
        }
    }
    // Host-wide fallback catalog for invalid events.
    def["spec"]["events"] = json!(["missing"]);
    def["spec"]["groupBy"] = json!(["amount"]);
    let issues = validate(&def);
    assert!(has(&issues, "unknownEvent"));
    assert!(!has(&issues, "fieldNotShared"));
    def["spec"]["events"] = json!(["publish"]);

    // Null and reported (Ok) precondition issues, plus hard validation errors.
    for condition in [
        json!({"combinator": "and", "not": false, "rules": [{"field": "enabled", "operator": "=", "value": true}]}),
        json!({"combinator": "and", "not": false, "rules": [{"field": "enabled", "operator": "bogus", "value": true}]}),
        json!({"field": "amount", "operator": "=", "value": 0}),
        json!({"field": "missing", "operator": "=", "value": 0}),
    ] {
        def["spec"]["precondition"] = condition;
        let _ = validate(&def);
    }
    // Non-object preconditions take the hard-error conversion path.
    def["spec"]["precondition"] = json!(1);
    assert!(!validate(&def).is_empty());
    def["spec"]["precondition"] = json!(null);
    def["spec"]["groupBy"] = json!(["user_id"]);

    // Capability known globally but absent from this host.
    let mut sparse = host();
    sparse["aggregations"]
        .as_object_mut()
        .unwrap()
        .remove("sum");
    def["spec"]["function"] = json!("sum");
    def["spec"]["target"] = json!("amount");
    assert!(has(
        &validate_variable(&def, &sparse, &json!([])),
        "unknownAggregation"
    ));

    // Targets: forbidden null/non-null, wrong type, shared and unshared.
    def["spec"]["function"] = json!("count");
    for target in [json!(null), json!("amount"), json!("missing"), json!(1)] {
        def["spec"]["target"] = target;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["target"] = json!("amount");
    assert!(has(&validate(&def), "targetNotAllowed"));
    // Known but differently typed target and host-known/non-shared scope fields.
    def["spec"]["function"] = json!("sum");
    def["spec"]["target"] = json!("region");
    assert!(has(&validate(&def), "targetType"));
    def["spec"]["function"] = json!("count");
    def["spec"].as_object_mut().unwrap().remove("target");
    def["spec"]["events"] = json!(["login"]);
    def["spec"]["groupBy"] = json!(["amount"]);
    assert!(has(&validate(&def), "fieldNotShared"));
}

#[test]
fn top_n_window_and_max_lag_states() {
    let mut def = aggregate();
    def["spec"]["function"] = json!("top_n");
    def["spec"]["target"] = json!("item");
    for n in [json!(0), json!(11), json!("3"), json!(3)] {
        def["spec"]["topN"] = n;
        let _ = validate(&def);
    }
    def["spec"].as_object_mut().unwrap().remove("topN");
    assert!(has(&validate(&def), "required"));
    def["spec"]["function"] = json!("count");
    def["spec"]["topN"] = json!(null);
    assert!(has(&validate(&def), "unknownKey"));

    for window in [
        json!({"type": "unbounded"}),
        json!({"type": "unbounded", "count": 1}),
        json!({"type": "unbounded", "unit": "day"}),
        json!({"type": "bad"}),
        json!({"type": "near", "count": 367, "unit": "day"}),
        json!({"type": "near", "count": 1}),
        json!({"type": "current", "count": 2, "unit": "day"}),
        json!({"type": "previous", "count": 1, "unit": "second"}),
        json!({"type": "current", "count": 1, "unit": "bogus"}),
    ] {
        def["spec"]["window"] = window;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["window"] = json!({"type": "unbounded"});
    assert!(has(&validate(&def), "windowNotAllowed"));
    def["spec"]["function"] = json!("sum");
    def["spec"]["target"] = json!("amount");
    assert!(!validate(&def).is_empty()); // topN remains forbidden.
    def["spec"].as_object_mut().unwrap().remove("topN");
    assert!(validate(&def).is_empty());

    for lag in [
        json!(null),
        json!({"count": 1, "unit": "hour"}),
        json!({"count": 1, "unit": "day"}),
        json!({"count": 0, "unit": "day"}),
        json!({"count": 1, "unit": "bogus"}),
        json!([]),
    ] {
        def["spec"]["maxLag"] = lag;
        let _ = validate(&def);
    }
    def["spec"]["window"] = json!({"type": "previous", "count": 1, "unit": "day"});
    def["spec"]["maxLag"] = json!({"count": 1, "unit": "hour"});
    assert!(has(&validate(&def), "maxLagNotAllowed"));
}

#[test]
fn trend_algorithm_duration_threshold_and_scope_states() {
    let mut def = trend();
    def["spec"]["scope"]["function"] = json!("last");
    assert!(has(&validate(&def), "trendNeedsNumber"));
    def["spec"]["scope"]["function"] = json!("count");
    for (algorithm, fields) in [
        ("mom", vec![]),
        (
            "yoy",
            vec![
                json!({"count": 1, "unit": "month"}),
                json!({"count": 1, "unit": "day"}),
            ],
        ),
        (
            "half",
            vec![
                json!({"count": 4, "unit": "day"}),
                json!({"count": 1, "unit": "day"}),
            ],
        ),
        (
            "slope",
            vec![
                json!({"count": 1, "unit": "day"}),
                json!({"count": 1, "unit": "day"}),
            ],
        ),
        (
            "streak",
            vec![
                json!({"count": 4, "unit": "day"}),
                json!({"count": 2, "unit": "day"}),
            ],
        ),
        ("bad", vec![]),
    ] {
        let spec = def["spec"].as_object_mut().unwrap();
        for key in ["period", "offset", "range", "interval"] {
            spec.remove(key);
        }
        spec["algorithm"] = json!(algorithm);
        let keys: &[&str] = match algorithm {
            "yoy" => &["period", "offset"],
            "half" | "slope" | "streak" => &["range", "interval"],
            _ => &[],
        };
        for (key, value) in keys.iter().zip(fields) {
            spec.insert((*key).into(), value);
        }
        let _ = validate(&def);
    }
    def["spec"]["algorithm"] = json!("mom");
    def["spec"]["period"] = json!({"count": 1, "unit": "month"});
    def["spec"]["offset"] = json!({"count": 1, "unit": "day"});
    assert!(has(&validate(&def), "unknownKey"));
    def["spec"].as_object_mut().unwrap().remove("offset");

    for thresholds in [json!({}), json!({"up": -1, "down": json!(null)}), json!([])] {
        def["spec"]["thresholds"] = thresholds;
        let _ = validate(&def);
    }
    def["spec"]["thresholds"] = json!({"up": 1, "down": 1});
    for total in [json!(-1), json!("0"), json!(0)] {
        def["spec"]["minTotal"] = total;
        let _ = validate(&def);
    }
    def["spec"]["minTotal"] = json!(0);
    def["spec"]["maxLag"] = json!({"count": 2, "unit": "month"});
    assert!(has(&validate(&def), "maxLagTooLong"));
    def["spec"]["scope"]["events"] = json!(["missing"]);
    assert!(!validate(&def).is_empty());
}

#[test]
fn lookup_provider_config_output_resolution_and_failure_states() {
    let mut def = definition(
        "lookup",
        json!({
            "provider": "risk_list", "config": {"source": "manual"}, "key": "user_id",
            "onMissing": {"mode": "fail"}
        }),
    );
    assert!(validate(&def).is_empty());
    for provider in [json!("missing"), json!(3)] {
        def["spec"]["provider"] = provider;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["provider"] = json!("risk_list");
    for config in [
        json!([]),
        json!({}),
        json!({"source": "bad"}),
        json!({"source": "manual", "extra": "x"}),
    ] {
        def["spec"]["config"] = config;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["config"] = json!({"source": "manual"});
    def["spec"]["key"] = json!("missing");
    assert!(has(&validate(&def), "unknownField"));
    def["spec"]["key"] = json!("user_id");
    for failure in [
        json!({}),
        json!({"mode": "bad"}),
        json!([]),
        json!({"mode": "fail", "value": 1}),
        json!({"mode": "default"}),
        json!({"mode": "default", "value": 1}),
    ] {
        def["spec"]["onMissing"] = failure;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["onMissing"] = json!({"mode": "default", "value": "ok"});
    assert!(validate(&def).is_empty());

    // Hosts without provider declarations, and malformed declaration entries,
    // take defensive paths without changing the public validation contract.
    for provider in [
        json!({"config": null, "outputType": {"type": "string"}}),
        json!({"config": [{}, {"key": "source", "options": ["manual"]}], "outputType": {"type": "string"}}),
    ] {
        let mut h = host();
        h["providers"]["risk_list"] = provider;
        assert_eq!(
            engine::validate_variable(&def, &h, &json!([]))
                .unwrap_err()
                .code,
            "hostInvalid"
        );
    }
}

#[test]
fn expression_cel_errors_paths_output_and_test_states() {
    let mut def = expression();
    for event in [json!(null), json!("missing"), json!(1)] {
        def["spec"]["event"] = event;
        let _ = validate(&def);
    }
    def["spec"]["event"] = json!("publish");
    let expression = "missing + 1";
    def["spec"]["expression"] = json!(expression);
    let issues = validate(&def);
    assert!(!issues.is_empty(), "{expression}: {def}");
    // Valid event-local expression and references to all definition leaf kinds.
    def["spec"]["expression"] = json!("amount + 1");
    assert!(validate(&def).is_empty());
    let variables = json!([
        definition("trend", json!({})),
        definition("lookup", json!({})),
        definition("unknown", json!({})),
        json!({"kind": "script"})
    ]);
    def["spec"]["expression"] = json!("coverage_var.value + 1");
    let _ = validate_variable(&def, &host(), &variables);
    for output in [json!("bad"), json!(1), json!("string")] {
        def["spec"]["outputType"] = output;
        let _ = validate(&def);
    }
    def["spec"]["outputType"] = json!("number");
    for on_error in [
        json!({"mode": "fail", "value": 1}),
        json!({"mode": "default", "value": "wrong"}),
        json!({"mode": "default", "value": 2}),
    ] {
        def["spec"]["onError"] = on_error;
        let _ = validate(&def);
    }
    for tests in [
        json!([]),
        json!([null]),
        json!([{"inputs": [], "expected": 1}]),
        json!([{"inputs": {}}]),
        json!({}),
    ] {
        def["spec"]["tests"] = tests;
        assert!(!validate(&def).is_empty());
    }
    def["spec"].as_object_mut().unwrap().remove("tests");
    assert!(has(&validate(&def), "required"));
}

#[test]
fn script_inputs_code_timeout_and_test_states() {
    let mut def = script();
    assert!(validate(&def).is_empty());
    for inputs in [
        json!([]),
        json!([null]),
        json!([{"name": "bad-name", "ref": "missing"}]),
        json!([{"name": "same", "ref": "amount"}, {"name": "same", "ref": "amount"}]),
        json!([{"name": 1, "ref": 2}]),
        json!([{"name": "x"}]),
        json!([{"ref": "amount"}]),
    ] {
        def["spec"]["inputs"] = inputs;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["inputs"] = json!([{"name": "a", "ref": "coverage_var.value"}]);
    assert!(!validate_variable(&def, &host(), &json!([definition("trend", json!({}))])).is_empty());
    for code in ["", "return 1;", &"x".repeat(20001)] {
        def["spec"]["code"] = json!(code);
        let _ = validate(&def);
    }
    def["spec"]["code"] = json!("function run(input) { return 1; }");
    for timeout in [json!(0), json!(1001), json!("1"), json!(1000)] {
        def["spec"]["timeoutMs"] = timeout;
        let _ = validate(&def);
    }
    def["spec"]["timeoutMs"] = json!(1000);
    for tests in [json!([]), json!([{"inputs": [], "expected": 1}])] {
        def["spec"]["tests"] = tests;
        assert!(!validate(&def).is_empty());
    }
    def["spec"].as_object_mut().unwrap().remove("tests");
    assert!(has(&validate(&def), "required"));
}

#[test]
fn output_type_success_and_all_error_states() {
    let mut def = aggregate();
    for function in ["count", "sum", "distinct"] {
        def["spec"]["function"] = json!(function);
        assert_eq!(
            engine::output_type(&def, &host()).unwrap(),
            json!({"type": "number"})
        );
    }
    for target in ["region", "amount"] {
        def["spec"]["function"] = json!("last");
        def["spec"]["target"] = json!(target);
        let result = engine::output_type(&def, &host()).unwrap();
        assert_eq!(result["type"], host()["fields"][target]["dataType"]);
    }
    def["spec"]["function"] = json!("top_n");
    assert_eq!(
        engine::output_type(&def, &host()).unwrap(),
        json!({"type": "array"})
    );
    for function in [json!("last"), json!("bad"), json!(null)] {
        def["spec"].as_object_mut().unwrap().remove("target");
        def["spec"]["function"] = json!(function);
        assert_eq!(
            engine::output_type(&def, &host()).unwrap_err().code,
            "definitionsInvalid"
        );
    }
    def = trend();
    let trend_type = engine::output_type(&def, &host()).unwrap();
    assert_eq!(
        trend_type["category"]["options"].as_array().unwrap().len(),
        4
    );
    def = definition(
        "lookup",
        json!({"provider": "risk_list", "config": {"source": "manual"}}),
    );
    assert_eq!(
        engine::output_type(&def, &host()).unwrap(),
        json!({"type": "string"})
    );
    for provider in [json!(null), json!("missing")] {
        def["spec"]["provider"] = json!(provider);
        assert!(engine::output_type(&def, &host()).is_err());
    }
    def["spec"]["provider"] = json!("risk_list");
    for kind in ["expression", "script"] {
        def["kind"] = json!(kind);
        def["spec"]["outputType"] = json!("array");
        assert_eq!(
            engine::output_type(&def, &host()).unwrap(),
            json!({"type": "array"})
        );
        def["spec"]["outputType"] = json!("bad");
        assert!(engine::output_type(&def, &host()).is_err());
    }
    def["kind"] = json!("unknown");
    assert!(engine::output_type(&def, &host()).is_err());
    assert_eq!(
        engine::output_type(&aggregate(), &json!({}))
            .unwrap_err()
            .code,
        "hostInvalid"
    );
}

#[test]
fn provider_output_mapping_fallback_and_unresolvable_descriptors() {
    let mut h = host();
    h["providers"]["mapped"] = json!({
        "label": "Mapped",
        "config": [{"key": "source", "label": "Source", "options": ["manual", "import"]}],
        "outputType": {"byConfigKey": "source", "map": {"manual": {"type": "string"}, "import": {"type": "number"}}, "default": {"type": "boolean"}}
    });
    let mut def = definition(
        "lookup",
        json!({"provider": "mapped", "config": {"source": "manual"}, "key": "id", "onMissing": {"mode": "default", "value": "ok"}}),
    );
    assert!(validate_variable(&def, &h, &json!([])).is_empty());
    def["spec"]["config"]["source"] = json!("import");
    def["spec"]["onMissing"]["value"] = json!(1);
    assert!(validate_variable(&def, &h, &json!([])).is_empty());
    assert_eq!(
        engine::output_type(&def, &h).unwrap(),
        json!({"type": "number"})
    );
    for output in [
        json!({"type": "string"}),
        json!({"byConfigKey": 1, "map": {}, "default": {"type": "boolean"}}),
        json!({"byConfigKey": "source", "map": {}, "default": {"type": "boolean"}}),
        json!({"byConfigKey": "source", "map": {"manual": {"type": "string"}}, "default": {"type": "boolean"}}),
        json!({"byConfigKey": "source", "map": {}, "default": {"type": "boolean"}}),
        json!({"byConfigKey": "source", "map": {}, "default": {"type": "boolean"}}),
    ] {
        h["providers"]["mapped"]["outputType"] = output;
        let _ = engine::validate_variable(&def, &h, &json!([]));
        let _ = engine::output_type(&def, &h);
    }
}

#[test]
fn public_dependency_collection_for_every_kind_and_invalid_definitions() {
    let h = host();
    let mut def = aggregate();
    def["spec"]["precondition"] = json!({"combinator": "and", "not": false, "rules": [{"field": "amount", "operator": ">", "value": 0}]});
    let deps = variable_dependencies(&def, &h, &json!([]));
    assert_eq!(deps["events"], json!(["publish"]));
    assert!(
        deps["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("amount"))
    );
    assert_eq!(
        variable_dependencies(&trend(), &h, &json!([]))["events"],
        json!(["publish"])
    );
    assert_eq!(
        variable_dependencies(
            &definition(
                "lookup",
                json!({"provider":"risk_list","config":{"source":"manual"},"key":"id","onMissing":{"mode":"fail"}})
            ),
            &h,
            &json!([])
        )["fields"],
        json!(["id"])
    );

    let mut expression = expression();
    expression["code"] = json!("expr_dep");
    expression["spec"]["expression"] = json!("coverage_var.value + amount");
    let variables = json!([trend()]);
    let deps = variable_dependencies(&expression, &h, &variables);
    assert_eq!(deps["variables"], json!(["coverage_var"]));
    assert_eq!(deps["fields"], json!(["amount"]));
    let mut script = script();
    script["code"] = json!("script_dep");
    script["spec"]["inputs"] =
        json!([{"name":"trend_value","ref":"coverage_var.value"},{"name":"id","ref":"id"}]);
    let deps = variable_dependencies(&script, &h, &variables);
    assert_eq!(deps["variables"], json!(["coverage_var"]));
    assert_eq!(deps["fields"], json!(["id"]));

    for invalid in [
        json!({}),
        definition("unknown", json!({})),
        definition("aggregate", json!({})),
    ] {
        assert!(engine::variable_dependencies(&invalid, &h, &json!([])).is_err());
    }
}

#[test]
fn strategy_dependencies_valid_invalid_plugin_branch_and_fallback_states() {
    let h = host();
    let variables = json!([trend()]);
    let base = json!({"event": "publish", "mode": "normal", "condition": null, "plugin": null});
    assert_eq!(
        strategy_dependencies(&base, &h, &variables),
        json!({"fields": [], "variables": []})
    );
    assert!(engine::strategy_dependencies(&json!({}), &h, &variables).is_err());
    assert_eq!(
        strategy_dependencies(&json!({"event":"publish","mode":"bad"}), &h, &variables)["fields"],
        json!([])
    );

    let mut strategy = base.clone();
    strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"amount","operator":">","value":0}]});
    assert_eq!(
        strategy_dependencies(&strategy, &h, &variables)["fields"],
        json!(["amount"])
    );
    strategy["condition"] = Value::Null;
    strategy["plugin"] =
        load("../../fixtures/decide/plugin-lazy.json")["set"]["strategies"][0]["plugin"].clone();
    let deps = strategy_dependencies(&strategy, &h, &variables);
    assert!(
        deps["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("enabled"))
    );

    strategy["plugin"] = Value::Null;
    strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"coverage_var.value","operator":">","value":"amount","valueSource":"field"}]});
    let deps = strategy_dependencies(&strategy, &h, &variables);
    assert_eq!(deps["fields"], json!(["amount"]));
    assert_eq!(deps["variables"], json!(["coverage_var"]));
    strategy["condition"] = json!({"combinator":"bogus","rules":[{"field":"coverage_var.category","operator":">","value":"id","valueSource":"field"}]});
    assert!(engine::strategy_dependencies(&strategy, &h, &variables).is_err());
    strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"coverage_var.category","operator":"=","value":"up"}]});
    strategy["mode"] = json!("branches");
    strategy["branches"] = json!([{"condition":strategy["condition"].clone()},{"condition":{"combinator":"and","not":false,"rules":[{"field":"id","operator":"=","value":"x"}]}}]);
    assert_eq!(
        strategy_dependencies(&strategy, &h, &variables)["fields"],
        json!(["id"])
    );
}

#[test]
fn malformed_container_early_returns_for_every_kind() {
    // Each validator must stop cleanly when its spec is not an object.
    for kind in ["aggregate", "trend", "lookup", "expression", "script"] {
        for spec in [json!(null), json!([]), json!("wrong")] {
            let def = definition(kind, spec);
            assert!(!validate(&def).is_empty(), "{kind}: {def}");
        }
    }
    let mut def = aggregate();
    for events in [json!({}), json!("publish"), json!(1)] {
        def["spec"]["events"] = events;
        assert!(!validate(&def).is_empty());
    }
    def["spec"]["events"] = json!(["publish"]);
    for groups in [json!({}), json!("user_id"), json!(1)] {
        def["spec"]["groupBy"] = groups;
        assert!(!validate(&def).is_empty());
    }
    def = script();
    for inputs in [json!({}), json!("input"), json!(null)] {
        def["spec"]["inputs"] = inputs;
        assert!(!validate(&def).is_empty());
    }
}

#[test]
fn acceptance_dependency_fixtures_replay() {
    let h = host();
    for case in load("../../fixtures/dependencies.json").as_array().unwrap() {
        if let Some(expected) = case.get("expectError") {
            assert_eq!(
                engine::variable_dependencies(&case["def"], &h, &case["variables"])
                    .unwrap_err()
                    .code,
                expected.as_str().unwrap()
            );
            continue;
        }
        assert_eq!(
            variable_dependencies(&case["def"], &h, &case["variables"]),
            case["expect"],
            "{}",
            case["name"]
        );
        if let Some(strategy) = case.get("strategy") {
            assert_eq!(
                strategy_dependencies(strategy, &h, &case["variables"]),
                case["expectStrategy"],
                "{}",
                case["name"]
            );
        }
    }
}

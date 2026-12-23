use super::*;
use serde_json::json;
fn host() -> Value {
    serde_json::from_str(include_str!("../../../../fixtures/host.json")).unwrap()
}

#[test]
fn precondition_catalog_errors_and_nested_error_decoding() {
    let mut issues = Vec::new();
    validate_precondition(
        &json!({"op":"always"}),
        &json!(null),
        &host(),
        &[],
        &mut issues,
    );
    assert!(!issues.is_empty());
    for depth in 0..6 {
        let mut detail = json!([{"code":"x","path":[],"params":{}}]).to_string();
        for _ in 0..depth {
            detail = json!(detail).to_string();
        }
        let error = EngineError::input("definitionsInvalid", detail);
        assert_eq!(cel_error_issues(&error).is_some(), depth < 4);
    }
    for detail in ["null", "1", "{}", "not json"] {
        assert!(cel_error_issues(&EngineError::input("x", detail)).is_none());
    }
    let error = EngineError::input(
        "x",
        json!({"detail":json!([{"code":"nested"}]).to_string()}).to_string(),
    );
    assert_eq!(cel_error_issues(&error).unwrap()[0]["code"], "nested");
}

#[test]
fn expression_forwarding_and_provider_defensive_branches() {
    let h = host();
    for expression in ["unknown()", "x +", "'unterminated"] {
        let mut issues = Vec::new();
        validate_expression(
            &json!({"event":"publish","expression":expression,"outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{},"expected":1}]}),
            &h,
            &json!([]),
            None,
            &mut issues,
        );
        assert!(!issues.is_empty(), "{expression}");
    }
    let mut issues = Vec::new();
    validate_provider_config(
        &json!({}),
        &json!({"config":[null,{"key":"source","options":["manual"]}]}),
        "p",
        &[],
        &[],
        &mut issues,
    );
    assert!(!issues.is_empty());
    validate_provider_config(
        &json!({"source":"other"}),
        &json!({"config":[{"key":"source","options":["manual"]}]}),
        "p",
        &[],
        &[],
        &mut issues,
    );
    assert_eq!(
        resolve_provider_output(
            &json!({"byConfigKey":"kind","map":{"a":{"type":"number"}},"default":{"type":"string"}}),
            &json!({"kind":"a"})
        ),
        Some(json!({"type":"number"}))
    );
    assert_eq!(
        resolve_provider_output(
            &json!({"byConfigKey":"kind","map":{},"default":{"type":"string"}}),
            &json!({"kind":"b"})
        ),
        Some(json!({"type":"string"}))
    );
    assert_eq!(
        resolve_provider_output(&json!({"byConfigKey":"kind","map":{}}), &json!({})),
        None
    );
    assert_eq!(
        resolve_provider_output(&json!({"byConfigKey":1,"map":{}}), &json!({})),
        None
    );
}

#[test]
fn provider_without_config_schema_is_total() {
    let mut issues = Vec::new();
    validate_provider_config(
        &json!({"anything":1}),
        &json!({}),
        "p",
        &[],
        &[],
        &mut issues,
    );
    assert!(issues.is_empty());
    validate_failure(
        &json!({"mode":"default","value":1}),
        Some(&json!({"type":"string"})),
        &[],
        "onMissing",
        &mut issues,
    );
    assert!(!issues.is_empty());
    validate_failure(
        &json!({"mode":"fail","value":1}),
        None,
        &[],
        "onError",
        &mut issues,
    );
    assert!(!issues.is_empty());
}

#[test]
fn validation_reports_scope_window_trend_and_lookup_contract_errors() {
    let h = host();
    let mut issues = Vec::new();
    let sum = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"sum","target":"enabled","window":{"type":"near","count":1,"unit":"day"},"maxLag":null});
    validate_aggregate(&sum, &h, &mut issues);
    assert!(issues.iter().any(|i| i["code"] == "targetType"));

    issues.clear();
    let unbounded = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count","window":{"type":"unbounded"},"maxLag":null});
    validate_aggregate(&unbounded, &h, &mut issues);
    assert!(issues.iter().any(|i| i["code"] == "windowNotAllowed"));

    issues.clear();
    let yoy = json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"yoy","period":{"count":1,"unit":"year"},"offset":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null});
    validate_trend(&yoy, &h, &mut issues);
    assert!(issues.iter().any(|i| i["code"] == "periodOverlap"));

    issues.clear();
    let mut half = yoy;
    half["algorithm"] = json!("half");
    half.as_object_mut().unwrap().remove("period");
    half.as_object_mut().unwrap().remove("offset");
    half["range"] = json!({"count":1,"unit":"day"});
    half["interval"] = json!({"count":1,"unit":"day"});
    half["thresholds"] = json!({"up":-1,"down":1});
    validate_trend(&half, &h, &mut issues);
    assert!(issues.iter().any(|i| i["code"] == "seriesPoints"));
    assert!(issues.iter().any(|i| i["code"] == "outOfRange"));

    issues.clear();
    validate_lookup(
        &json!({"provider":"risk_list","config":{"source":"manual"},"key":"missing","onMissing":{"mode":"fail"}}),
        &h,
        &mut issues,
    );
    assert!(issues.iter().any(|i| i["code"] == "unknownField"));
}

#[test]
fn output_type_and_validation_early_returns() {
    let h = host();
    assert!(output_type(&json!({"kind":"aggregate","spec":{"function":"last"}}), &h).is_err());
    assert!(
        output_type(
            &json!({"kind":"aggregate","spec":{"function":"last","target":"kind"}}),
            &h
        )
        .is_ok()
    );
    assert!(
        output_type(
            &json!({"kind":"lookup","spec":{"provider":"missing","config":{}}}),
            &h
        )
        .is_err()
    );
    assert!(
        output_type(
            &json!({"kind":"expression","spec":{"outputType":"bad"}}),
            &h
        )
        .is_err()
    );
    assert!(output_type(&json!({"kind":"other","spec":{}}), &h).is_err());
    assert!(
        output_type(
            &json!({"kind":"expression","spec":{"outputType":"number"}}),
            &json!({})
        )
        .is_err()
    );
    let mut issues = Vec::new();
    validate_script(
        &json!({"inputs":[],"code":1,"outputType":"number","onError":{"mode":"fail"},"timeoutMs":1,"tests":[{"expected":1}]}),
        &h,
        &json!([]),
        None,
        &mut issues,
    );
    assert!(!issues.is_empty());
    let mut fields = BTreeSet::new();
    let mut variables = BTreeSet::new();
    classify_references(
        &["amount".to_owned()],
        &h,
        &Value::Null,
        &mut fields,
        &mut variables,
    );
    assert!(fields.contains("amount"));
    let expression = json!({"code":"self","kind":"expression","spec":{"event":"publish","expression":"self","outputType":"number","tests":[]}});
    assert!(
        !expression_known(&h, &json!([expression]), Some("publish"), Some("self"))
            .contains(&"self".to_owned())
    );
    let case: Value =
        serde_json::from_str(include_str!("../../../../fixtures/decide/plugin-lazy.json")).unwrap();
    let dependencies =
        strategy_dependencies(&case["set"]["strategies"][0], &h, &json!([])).unwrap();
    assert!(!dependencies["fields"].as_array().unwrap().is_empty());
    let branch =
        json!({"event":"publish","mode":"branches","branches":[{"condition":null,"outputs":{}}]});
    let _ = strategy_dependencies(&branch, &h, &json!([]));
}

#[test]
fn validation_false_and_error_branches() {
    let h = host();
    let mut aggregate = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"sum","target":"amount","window":{"type":"near","count":1,"unit":"day"},"maxLag":null});
    let def = json!({"version":1,"code":"coverage_var","name":"V","description":"","kind":"aggregate","spec":aggregate});
    assert!(
        validate_variable(&def, &h, &json!([])).unwrap().is_empty(),
        "{:?}",
        validate_variable(&def, &h, &json!([])).unwrap()
    );
    aggregate.as_object_mut().unwrap().remove("maxLag");
    let def = json!({"version":1,"code":"coverage_var","name":"V","description":"","kind":"aggregate","spec":aggregate});
    assert!(!validate_variable(&def, &h, &json!([])).unwrap().is_empty());
    let aggregate = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count","window":{"type":"near","count":"bad","unit":"day"},"maxLag":null});
    let def = json!({"version":1,"code":"coverage_var","name":"V","description":"","kind":"aggregate","spec":aggregate});
    assert!(!validate_variable(&def, &h, &json!([])).unwrap().is_empty());
    let aggregate = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"mystery","window":{"type":"unbounded"},"maxLag":null});
    let def = json!({"version":1,"code":"coverage_var","name":"V","description":"","kind":"aggregate","spec":aggregate});
    assert!(!validate_variable(&def, &h, &json!([])).unwrap().is_empty());
    let mut expression = json!({"event":"publish","expression":1,"outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{},"expected":1}]});
    let mut issues = Vec::new();
    validate_expression(&expression, &h, &json!([]), None, &mut issues);
    assert!(!issues.is_empty());
    expression.as_object_mut().unwrap().remove("tests");
    issues.clear();
    validate_expression(&expression, &h, &json!([]), None, &mut issues);
    assert!(
        issues
            .iter()
            .any(|i| i["code"] == "required" && i["path"] == json!(["spec", "tests"]))
    );
    let mut script = json!({"inputs":[],"code":"function run(input) { return 1; }","outputType":"number","onError":{"mode":"fail"},"timeoutMs":1,"tests":[{"inputs":{},"expected":1}]});
    issues.clear();
    validate_script(&script, &h, &json!([]), None, &mut issues);
    assert!(!issues.is_empty());
    script["code"] = json!(1);
    issues.clear();
    validate_script(&script, &h, &json!([]), None, &mut issues);
    assert!(!issues.is_empty());
    let mut lookup = json!({"provider":"risk_list","config":{"source":"manual"},"key":"missing","onMissing":{"mode":"fail"}});
    issues.clear();
    validate_lookup(&lookup, &h, &mut issues);
    assert!(!issues.is_empty());
    lookup["key"] = json!("user_id");
    issues.clear();
    validate_lookup(&lookup, &h, &mut issues);
    assert!(issues.is_empty());
    let trend = json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"yoy","period":{"count":1,"unit":"year"},"offset":{"count":1,"unit":"year"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null});
    issues.clear();
    validate_trend(&trend, &h, &mut issues);
    assert!(issues.is_empty());
    assert!(variable_dependencies(
        &json!({"code":"x","kind":"expression","spec":{"event":"publish","expression":"x +","outputType":"number"}}),
        &h,
        &json!([]),
    ).is_err());
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"normal","condition":null,"plugin":{"plugin":"http","config":{},"inputs":{"x":"amount"},"outputs":[],"precondition":null,"postcondition":null}}),
        &h,
        &json!([]),
    );
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"branches","branches":null}),
        &h,
        &json!([]),
    );
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"branches","branches":[]}),
        &h,
        &json!([]),
    );
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"normal","condition":null,"plugin":{}}),
        &h,
        &json!([]),
    );
    let _ = variable_dependencies(
        &json!({"code":"x","kind":"expression","spec":{"event":"publish","expression":"amount + 1","outputType":"number"}}),
        &h,
        &json!([]),
    );
    assert!(expression_known(&h, &Value::Null, None, None).is_empty());
    for spec in [
        json!({"count":0,"unit":"day"}),
        json!({"count":1}),
        json!({"count":1,"unit":"bad"}),
    ] {
        let mut issues = Vec::new();
        validate_duration(&spec, &[], &mut issues);
        assert!(!issues.is_empty());
    }
    let mut issues = Vec::new();
    validate_scope(&Value::Null, &h, &[], &mut issues, false);
    assert!(!issues.is_empty());
    issues.clear();
    validate_scope(
        &json!({"events":["publish"],"groupBy":["user_id"],"function":"count"}),
        &h,
        &[],
        &mut issues,
        false,
    );
    assert!(!issues.is_empty());
    for window in [
        json!({}),
        json!({"type":"bad"}),
        json!({"type":"near","unit":"day"}),
    ] {
        issues.clear();
        validate_window(&window, &[], &mut issues);
        assert!(!issues.is_empty());
    }
    for scope in [
        json!({"events":["publish"],"precondition":null,"groupBy":["user_id"]}),
        json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"}),
    ] {
        issues.clear();
        validate_trend(
            &json!({"scope":scope,"algorithm":"mom","period":{"count":1,"unit":"year"},"offset":1,"thresholds":1,"maxLag":null}),
            &h,
            &mut issues,
        );
        assert!(!issues.is_empty());
    }
    issues.clear();
    validate_lookup(
        &json!({"provider":"risk_list","key":"user_id"}),
        &h,
        &mut issues,
    );
    assert!(!issues.is_empty());
    issues.clear();
    validate_lookup(
        &json!({"provider":"risk_list","config":{"source":"manual"},"onMissing":{"mode":"fail"}}),
        &h,
        &mut issues,
    );
    assert!(!issues.is_empty());
    assert_eq!(
        resolve_provider_output(
            &json!({"byConfigKey":"kind","map":{}}),
            &json!({"kind":"other"})
        ),
        None
    );
    assert!(cel_error_issues(&EngineError::input("x", json!({"detail":1}).to_string())).is_none());
    issues.clear();
    validate_expression(
        &json!({"expression":"","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{},"expected":1}]}),
        &h,
        &json!([]),
        None,
        &mut issues,
    );
    assert!(!issues.is_empty());
    issues.clear();
    validate_script(
        &json!({"inputs":[],"outputType":"number","onError":{"mode":"fail"},"timeoutMs":1,"tests":[{"inputs":{},"expected":1}]}),
        &h,
        &json!([]),
        None,
        &mut issues,
    );
    assert!(!issues.is_empty());
    assert_eq!(
        resolve_provider_output(&json!({"byConfigKey":"kind","map":{}}), &json!({"kind":1})),
        None
    );
    let deps = variable_dependencies(
        &json!({"version":1,"code":"valid_var","name":"V","description":"","kind":"aggregate","spec":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count","window":{"type":"near","count":1,"unit":"day"},"maxLag":null}}),
        &h,
        &json!([]),
    ).unwrap();
    assert!(
        deps["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("user_id"))
    );
    let plan = json!({"plugin":"risk_list","config":{"source":"manual"},"inputs":{"x":"amount"},"outputs":[],"precondition":null,"postcondition":null});
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"normal","condition":null,"plugin":plan}),
        &h,
        &json!([]),
    );
    let _ = strategy_dependencies(
        &json!({"event":"publish","mode":"branches","branches":[{"condition":{"combinator":"and","not":false,"rules":[{"field":"amount","operator":">","value":0}]},"outputs":{}}]}),
        &h,
        &json!([]),
    );
    issues.clear();
    validate_max_lag(
        &json!({"count":1,"unit":"hour"}),
        Some("near"),
        None,
        &h,
        &[],
        &mut issues,
    );
    assert!(issues.is_empty());
    issues.clear();
    validate_trend(
        &json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"half","range":1,"interval":1,"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}),
        &h,
        &mut issues,
    );
    assert!(!issues.is_empty());
    let scope = json!({"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"sum","target":"amount"});
    assert_eq!(
        validate_scope(&scope, &h, &[], &mut issues, false)
            .unwrap()
            .2,
        Some("amount".to_owned())
    );
}

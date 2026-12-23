use super::*;
#[test]
fn references_use_longest_known_leaf() {
    let host = json!({"expression": {"functions": ["size"], "methods": ["contains"]}});
    let known = vec!["a".into(), "a.b".into(), "z".into()];
    assert_eq!(
        expression_references("size(z) > 0 && a.b.c.contains('x')", &host, &known).unwrap(),
        vec!["a.b", "z"]
    );
    assert_eq!(
        expression_references("x.y == 1", &host, &["x".into()]).unwrap(),
        vec!["x"]
    );
    assert!(expression_references("unknown.deep == 1", &host, &["x".into()]).is_err());
}

#[test]
fn cel_keeps_int_double_semantics() {
    let host = json!({"expression": {"functions": ["int", "double"], "methods": []}});
    assert!(evaluate_expression("x / 2", &json!({"x": 1.0}), &host, "number").is_err());
    assert_eq!(
        evaluate_expression("double(1) / 2.0", &json!({}), &host, "number").unwrap(),
        json!(0.5)
    );
    assert_eq!(
        evaluate_expression("int(5) / 2", &json!({}), &host, "number").unwrap(),
        json!(2.0)
    );
    assert!(evaluate_expression("int(x) / 2.0", &json!({"x": 5}), &host, "number").is_err());
    assert!(evaluate_expression("double(x) / 2", &json!({"x": 5}), &host, "number").is_err());
    assert_eq!(
        evaluate_expression("50 > 49.5", &json!({}), &host, "boolean").unwrap(),
        json!(true)
    );
}

#[test]
fn macro_whitelist_and_bound_variables() {
    let host = json!({"expression": {"functions": ["has"], "methods": ["all", "map"]}});
    let known = vec!["rows".into()];
    assert_eq!(
        expression_references("rows.all(x, has(x.name))", &host, &known).unwrap(),
        vec!["rows"]
    );
    assert_eq!(
        expression_references("rows.map(x, x + 1)", &host, &known).unwrap(),
        vec!["rows"]
    );
    assert!(expression_references("rows.filter(x, x > 0)", &host, &known).is_err());
    assert!(expression_references("rows.existsOne(x, x > 0)", &host, &known).is_err());
}

#[test]
fn output_validation_is_strict() {
    assert!(validate_output_type(json!("2024-02-29"), "date").is_ok());
    assert!(validate_output_type(json!("2023-02-29"), "date").is_err());
    assert!(validate_output_type(json!("2024-01-01T00:00:00+08:00"), "datetime").is_ok());
    assert!(validate_output_type(json!("2024-01-01"), "datetime").is_err());
    assert!(output_value_matches(&json!(["a", "b"]), "array"));
    assert!(!output_value_matches(&json!(["a", 1]), "array"));
}

#[test]
fn test_results_have_exact_reasons_and_ignore_defaults() {
    let mut host: Value =
        serde_json::from_str(include_str!("../../../../fixtures/host.json")).unwrap();
    host["expression"]["functions"] = json!([]);
    host["expression"]["methods"] = json!([]);
    host["fields"]["x"] = json!({"label": "X", "dataType": "number"});
    host["events"]["publish"]["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!("x"));
    let variables = json!([]);
    let def = json!({"version": 1, "code": "ratio_test", "name": "Ratio", "description": "", "kind": "expression", "spec": {
        "event": "publish", "expression": "x / 2.0", "outputType": "number",
        "onError": {"mode": "default", "value": 1},
        "tests": [
            {"inputs": {}, "expected": 2},
            {"inputs": {"x": 4}, "expected": 2},
            {"inputs": {"x": 3}, "expected": 9}
        ]
    }});
    let results = run_variable_tests(&def, &host, &variables, None).unwrap();
    assert_eq!(results[0]["reason"], "missingInput");
    assert_eq!(results[1]["pass"], true);
    assert_eq!(results[2]["reason"], "mismatch");
}

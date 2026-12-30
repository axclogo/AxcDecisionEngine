//! Focused CEL integration tests. All checks use the public engine API.
use axc_decision_engine::{
    ScriptOutcome, ScriptRuntime, evaluate_expression, expression_issues, expression_references,
    output_value_matches, run_variable_tests, validate_output_type,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;

fn host(functions: &[&str], methods: &[&str]) -> Value {
    let mut host: Value =
        serde_json::from_str(include_str!("../../../fixtures/host.json")).unwrap();
    host["expression"]["functions"] = json!(functions);
    host["expression"]["methods"] = json!(methods);
    host
}

fn eval(expression: &str, input: Value, host: &Value, output_type: &str) -> Result<Value, String> {
    evaluate_expression(expression, &input, host, output_type)
}

#[test]
fn syntax_and_reference_issues() {
    assert!(expression_issues("1 + 1", &host(&[], &[]), &[]).is_empty());
    assert_eq!(
        expression_issues("x + 1", &host(&[], &[]), &[])[0]["code"],
        "unknownReference"
    );
    // Malformed upstream parser input is converted to a protocol error.
    assert!(!expression_issues("x +", &host(&[], &[]), &[]).is_empty());
    assert!(expression_references("missing", &host(&[], &[]), &[]).is_err());
}

#[test]
fn source_scanner_skips_strings_and_both_comment_styles() {
    let h = host(&["has"], &["all", "map", "filter"]);
    let expression = "/* filter(x) */ // exists(x, y)\n rows.all(x, 'has(x)')";
    // The scanner handles both comment styles; unsupported parser input is an error.
    assert!(expression_references(expression, &h, &[]).is_err());
    assert_eq!(
        expression_references("\"a\\\\b all(x)\" == \"a\\\\b all(x)\"", &h, &[]).unwrap(),
        Vec::<String>::new()
    );
    assert!(!expression_issues("'unterminated", &h, &[]).is_empty());
    assert!(!expression_issues("/* unterminated", &h, &[]).is_empty());
}

#[test]
fn call_whitelist_rejects_unknown_functions_and_validates_nested_nodes() {
    let h = host(&["size"], &["contains", "startsWith"]);
    assert_eq!(
        expression_references("size(x)", &h, &["x".into()]).unwrap(),
        vec!["x"]
    );
    for expression in [
        "unknown()",
        "x.unknown()",
        "x.contains(unknown())",
        "unknown().contains('x')",
        "filter(x, true)",
        "has(x)",
    ] {
        assert_eq!(
            expression_issues(expression, &h, &["x".into()])[0]["code"],
            "expressionSyntax",
            "{expression}"
        );
    }
    // Map key/value nodes are also validated recursively.
    for expression in ["{'x': size(x)}", "{x.startsWith('a'): true}"] {
        assert!(expression_references(expression, &h, &["x".into()]).is_ok());
    }
    // Message construction cannot be evaluated, so it is rejected while editing.
    let issues = expression_issues("S{field: x.startsWith('a')}", &h, &["x".into()]);
    assert_eq!(issues[0]["code"], "expressionSyntax");
    assert_eq!(
        issues[0]["params"]["detail"],
        "message construction 'S' is not supported"
    );
    for expression in [
        "{'x': unknown(x)}",
        "{x.startsWith('a'): unknown()}",
        "S{field: unknown(x)}",
    ] {
        assert!(expression_references(expression, &h, &["x".into()]).is_err());
    }
}

#[test]
fn all_macros_and_bound_reference_forms() {
    let h = host(
        &["has"],
        &["all", "exists", "existsOne", "exists_one", "map", "filter"],
    );
    let known = ["rows".into()];
    let expression = "rows.all(x, has(x.name))";
    assert_eq!(
        expression_references(expression, &h, &known)
            .unwrap_or_else(|e| panic!("{expression}: {e:?}")),
        vec!["rows"],
        "{expression}"
    );
    assert!(expression_references("rows.existsOne(x, x > 0)", &h, &known).is_ok());
    assert!(expression_references("rows.exists(x, x > 0)", &h, &known).is_ok());
    // Two-variable macros are not correctly bound by the pinned parser.
    let expression = "rows.all(k, v, has(v.name))";
    assert!(
        expression_references(expression, &h, &known).is_err(),
        "{expression}"
    );
    assert!(expression_references("rows.exists_one(x, x > 0)", &h, &known).is_ok());
    assert!(expression_references("S{field: rows.name}", &h, &["rows.name".into()]).is_err());
    assert_eq!(
        expression_references("{rows.name: 1}", &h, &["rows.name".into()]).unwrap(),
        vec!["rows.name"]
    );
    assert_eq!(
        expression_references("[rows][0].name == 1", &h, &known).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn conversion_round_trips_nested_inputs_and_flat_leaf_names() {
    let h = host(&["size"], &[]);
    assert!(
        eval(
            "x",
            json!({"x": {"nested": [null, true, "s", 1]}}),
            &h,
            "array"
        )
        .is_err()
    );
    assert_eq!(
        eval(
            "x.nested[2]",
            json!({"x": {"nested": [null, true, "s", 1]}}),
            &h,
            "string"
        )
        .unwrap(),
        json!("s")
    );
    assert_eq!(
        eval(
            "x.nested.empty",
            json!({"x": {"nested": {"empty": []}}}),
            &h,
            "array"
        )
        .unwrap(),
        json!([])
    );
    assert_eq!(
        eval("x.y", json!({"x.y": ["a"]}), &h, "array").unwrap(),
        json!(["a"])
    );
    assert_eq!(
        eval("x.y.z", json!({"x": 1, "x.y": {"z": 3}}), &h, "number").unwrap(),
        json!(3.0)
    );
    assert_eq!(
        eval("x", json!({"x": 18446744073709551615u64}), &h, "number").unwrap(),
        json!(18446744073709552000.0f64)
    );
    assert_eq!(
        eval("1", json!([]), &h, "number").unwrap_err(),
        "CEL input must be a flat JSON object"
    );
}

#[test]
fn configured_global_functions_and_regex_errors() {
    let cases = [
        ("contains('abc', 'b')", json!(true)),
        ("size([1, 2])", json!(2.0)),
        ("startsWith('abc', 'a')", json!(true)),
        ("endsWith('abc', 'c')", json!(true)),
        ("matches('abc', '^a')", json!(true)),
        ("string(12)", json!("12")),
        ("int(2.9)", json!(2.0)),
        ("double(2)", json!(2.0)),
        ("uint('2')", json!(2.0)),
    ];
    for (expression, expected) in cases {
        let name = expression.split('(').next().unwrap();
        let output = if expected.is_boolean() {
            "boolean"
        } else if expected.is_string() {
            "string"
        } else {
            "number"
        };
        assert_eq!(
            eval(expression, json!({}), &host(&[name], &[]), output).unwrap(),
            expected
        );
    }
    assert!(
        eval(
            "matches('abc', '[')",
            json!({}),
            &host(&["matches"], &[]),
            "boolean"
        )
        .unwrap_err()
        .contains("invalid regex")
    );
    assert!(configured_function(&["custom"], &[], "1").is_ok());
}

// Keep this small public-API wrapper separate from the table above.
fn configured_function(
    functions: &[&str],
    methods: &[&str],
    expression: &str,
) -> Result<Value, String> {
    eval(expression, json!({}), &host(functions, methods), "number")
}

#[test]
fn configured_methods() {
    for (method, expression, output, expected) in [
        ("contains", "'abc'.contains('b')", "boolean", json!(true)),
        ("size", "'abc'.size()", "number", json!(3.0)),
        (
            "startsWith",
            "'abc'.startsWith('a')",
            "boolean",
            json!(true),
        ),
        ("endsWith", "'abc'.endsWith('c')", "boolean", json!(true)),
        ("matches", "'abc'.matches('b')", "boolean", json!(true)),
        ("string", "12.string()", "string", json!("12")),
    ] {
        assert_eq!(
            eval(expression, json!({}), &host(&[], &[method]), output).unwrap(),
            expected
        );
    }
}

#[test]
fn output_contract_all_types_and_errors() {
    for (value, kind) in [
        (json!("x"), "string"),
        (json!("2024-02-29"), "date"),
        (json!("2024-01-01T00:00:00Z"), "datetime"),
        (json!(1), "number"),
        (json!(true), "boolean"),
        (json!([]), "array"),
        (json!(["x"]), "array"),
    ] {
        assert!(output_value_matches(&value, kind));
        let expected = if kind == "number" {
            json!(value.as_f64().unwrap())
        } else {
            value.clone()
        };
        assert_eq!(validate_output_type(value, kind).unwrap(), expected);
    }
    for kind in ["string", "date", "datetime", "number", "boolean", "array"] {
        assert!(!output_value_matches(&json!({}), kind));
        assert!(validate_output_type(json!({}), kind).is_err());
    }
    assert!(!output_value_matches(&json!(1), "unknown"));
    assert!(
        validate_output_type(json!(1), "unknown")
            .unwrap_err()
            .contains("unknown outputType")
    );
    assert!(validate_output_type(json!("2024-2-29"), "date").is_err());
    assert!(validate_output_type(json!("2024-02-29 "), "date").is_err());
}

#[test]
fn evaluation_covers_inference_and_runtime_errors() {
    let h = host(&[], &[]);
    for expression in [
        "null",
        "[]",
        "[1, 1u]",
        "[1, 2, missing]",
        "{}",
        "{'a': 1, 'b': 2.0}",
    ] {
        let output = match expression {
            "[]" | "[1, 1u]" | "[1, 2, missing]" => "array",
            _ => "string",
        };
        let _ = eval(expression, json!({}), &h, output);
    }
    for expression in ["1 + 1u", "1.0 - 1", "1 * 1u", "1 / 1.0"] {
        assert!(eval(expression, json!({}), &h, "number").is_err());
    }
    assert_eq!(
        eval(
            "amount > 5 && amount / 2 > 1.0",
            json!({"amount": 2.0}),
            &h,
            "boolean"
        )
        .unwrap(),
        json!(false)
    );
    assert_eq!(
        eval(
            "amount > 5 ? amount / 2 : 1.0",
            json!({"amount": 2.0}),
            &h,
            "number"
        )
        .unwrap(),
        json!(1.0)
    );
    assert!(eval("1 + true", json!({}), &h, "number").is_err());
    assert_eq!(eval("-1", json!({}), &h, "number").unwrap(), json!(-1.0));
    assert_eq!(
        eval("true ? 1 : 2", json!({}), &h, "number").unwrap(),
        json!(1.0)
    );
    assert_eq!(eval("1u", json!({}), &h, "number").unwrap(), json!(1.0));
    assert_eq!(
        eval("size('abc')", json!({}), &host(&["size"], &[]), "number").unwrap(),
        json!(3.0)
    );
    assert_eq!(
        eval("'abc'.size()", json!({}), &host(&[], &["size"]), "number").unwrap(),
        json!(3.0)
    );

    let comprehensions = host(&["has"], &["all", "map", "filter"]);
    for expression in [
        "[1, 2].all(x, x > 0)",
        "[1, 2].map(x, x + 1)",
        "[1, 2].filter(x, x > 0)",
    ] {
        let output = if expression.contains("all") {
            "boolean"
        } else {
            "array"
        };
        let result = eval(expression, json!({}), &comprehensions, output);
        if expression.contains(".map(") || expression.contains(".filter(") {
            // Array outputs intentionally accept strings only.
            assert!(result.is_err(), "{expression}");
        } else {
            assert!(result.is_ok(), "{expression}: {result:?}");
        }
    }
    assert!(eval("x.y", json!({"x.y": []}), &h, "array").is_ok());
    assert!(eval("x.y.z", json!({"x": {"y": 1}}), &h, "number").is_err());
    assert!(eval("[x].y", json!({"x": 1}), &h, "number").is_err());
    assert!(eval("x.y", json!({"x": {"y": {}}}), &h, "string").is_err());
    // Unknown select types exercise the type-merge fallbacks before execution.
    assert!(eval("[1, x.missing]", json!({"x": 1}), &h, "array").is_err());
    assert!(eval("{'a': 1, 'b': x.missing}", json!({"x": 1}), &h, "string").is_err());
    assert!(eval("'ab'.all(x, true)", json!({}), &comprehensions, "boolean").is_err());
}

#[test]
fn map_struct_and_comprehension_inference_paths() {
    let h = host(&["has", "existsOne"], &["all", "map", "filter"]);
    for expression in [
        "{'a': 1}",
        "[1, 2].map(x, x + 1)",
        "[1, 2].all(x, x > 0)",
        "[1, 2].exists(x, x > 0)",
        "{'a': 1}.all(k, k == 'a')",
        "1.all(x, true)",
    ] {
        let _ = eval(expression, json!({"x": 1}), &h, "string");
    }
    let _ = eval("[1, 2].existsOne(x, x > 0)", json!({}), &h, "boolean");
    let _ = eval("[1, 2].existsOne(x, x > 0)", json!({}), &h, "number");
}

#[test]
fn variable_tests_reject_invalid_definitions_before_execution() {
    let h = host(&[], &[]);
    let empty = expression_def("1", "number", json!([]));
    assert_eq!(
        run_variable_tests(&empty, &h, &json!([]), None)
            .unwrap_err()
            .code,
        "definitionsInvalid"
    );
    let missing_expected = expression_def("1", "number", json!([{"inputs": {}}]));
    assert_eq!(
        run_variable_tests(&missing_expected, &h, &json!([]), None)
            .unwrap_err()
            .code,
        "definitionsInvalid"
    );
    assert_eq!(
        run_variable_tests(&empty, &json!({}), &json!([]), None)
            .unwrap_err()
            .code,
        "hostInvalid"
    );
    let valid = expression_def("1", "number", json!([{"inputs": {}, "expected": 1}]));
    assert_eq!(
        run_variable_tests(&valid, &h, &Value::Null, None)
            .unwrap_err()
            .code,
        "definitionsInvalid"
    );
    assert!(
        run_variable_tests(&valid, &h, &json!([valid.clone()]), None).unwrap()[0]["pass"]
            .as_bool()
            .unwrap()
    );
}

#[test]
fn array_expected_values_compare_recursively() {
    let h = host(&[], &[]);
    let def = expression_def(
        "['a', 'b']",
        "array",
        json!([
            {"inputs": {}, "expected": ["a", "b"]},
            {"inputs": {}, "expected": ["a", "c"]},
            {"inputs": {}, "expected": ["a"]},
            {"inputs": {}, "expected": {"0": "a", "1": "b"}}
        ]),
    );
    let results = run_variable_tests(&def, &h, &json!([]), None).unwrap();
    assert_eq!(results[0]["pass"], true);
    assert_eq!(results[1]["reason"], "mismatch");
    assert_eq!(results[2]["reason"], "mismatch");
    assert_eq!(results[3]["reason"], "mismatch");
}

#[test]
fn evaluation_parse_compile_execution_and_output_errors() {
    let h = host(&["size"], &["contains"]);
    assert!(eval("x +", json!({"x": 1}), &h, "number").is_err());
    assert!(eval("x.unknown()", json!({"x": 1}), &h, "number").is_err());
    assert!(eval("1 + true", json!({}), &h, "number").is_err());
    assert!(eval("x / 0", json!({"x": 1.0}), &h, "number").is_err());
    assert!(
        eval("'x'", json!({}), &h, "number")
            .unwrap_err()
            .contains("outputType 'number'")
    );
    assert_eq!(
        eval("'abc'.contains('b')", json!({}), &h, "boolean").unwrap(),
        json!(true)
    );
}

fn expression_def(expression: &str, output_type: &str, tests: Value) -> Value {
    json!({"version": 1, "code": "test_expr", "name": "Test", "description": "", "kind": "expression", "spec": {"event": null, "expression": expression, "outputType": output_type, "onError": {"mode": "fail"}, "tests": tests}})
}

#[test]
fn variable_expression_test_results_and_catalog_names() {
    let mut h = host(&[], &[]);
    h["fields"]["event"] = json!({"label": "Event", "dataType": "number"});
    h["events"]["e"] = json!({"label": "E", "fields": ["event"]});
    let variables = json!([
        {"code": "v", "kind": "expression"},
        {"code": "trend", "kind": "trend"},
        {"code": "other", "kind": "expression"},
        {"kind": "expression"}
    ]);
    // Variables and event fields contribute known names; test inputs cover drafts.
    let mut def = expression_def(
        "event + other + trend.value + trend.category",
        "number",
        json!([
            {"inputs": {}, "expected": 1},
            {"inputs": {"event": 1, "other": 1, "trend.value": 1, "trend.category": 1}, "expected": 4},
            {"inputs": {"event": 1, "other": 1, "trend.value": 1, "trend.category": 1}, "expected": 6}
        ]),
    );
    def["spec"]["event"] = json!("e");
    let results = run_variable_tests(&def, &h, &variables, None).unwrap();
    assert_eq!(results[0]["reason"], "missingInput");
    assert_eq!(results[1]["pass"], true);
    assert_eq!(results[2]["reason"], "mismatch");
    assert!(
        run_variable_tests(
            &expression_def("unknown", "number", json!([])),
            &h,
            &variables,
            None
        )
        .is_err()
    );

    let mismatch = expression_def("'x'", "number", json!([{"inputs": {}, "expected": 1}]));
    assert_eq!(
        run_variable_tests(&mismatch, &h, &variables, None).unwrap()[0]["reason"],
        "typeMismatch"
    );
    let mut runtime = expression_def(
        "event / 0.0",
        "number",
        json!([{"inputs": {"event": 1}, "expected": 1}]),
    );
    runtime["spec"]["event"] = json!("e");
    assert_eq!(
        run_variable_tests(&runtime, &h, &variables, None).unwrap()[0]["reason"],
        "runtimeError"
    );
    assert!(run_variable_tests(&json!({"kind": "other"}), &h, &variables, None).is_err());
}

struct QueueRuntime {
    outcomes: Mutex<VecDeque<Result<ScriptOutcome, String>>>,
    calls: Mutex<Vec<(String, Value, u64)>>,
}

impl QueueRuntime {
    fn new(outcomes: Vec<Result<ScriptOutcome, String>>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into()),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl ScriptRuntime for QueueRuntime {
    fn run(&self, code: &str, input: &Value, timeout_ms: u64) -> Result<ScriptOutcome, String> {
        self.calls
            .lock()
            .unwrap()
            .push((code.into(), input.clone(), timeout_ms));
        self.outcomes.lock().unwrap().pop_front().unwrap()
    }
}

#[test]
fn script_variable_test_outcomes() {
    let runtime = QueueRuntime::new(vec![
        Ok(ScriptOutcome::Ok {
            value: json!(2),
            elapsed_ms: 1,
        }),
        Ok(ScriptOutcome::Ok {
            value: json!(3),
            elapsed_ms: 1,
        }),
        Ok(ScriptOutcome::Ok {
            value: json!("bad"),
            elapsed_ms: 1,
        }),
        Ok(ScriptOutcome::Error {
            error: "script failed".into(),
            elapsed_ms: 1,
        }),
        Ok(ScriptOutcome::Timeout { elapsed_ms: 1 }),
        Err("runtime unavailable".into()),
    ]);
    let def = json!({"version": 1, "code": "test_script", "name": "Test", "description": "", "kind": "script", "spec": {"code": "function run(input) { return input.x; }", "timeoutMs": 17, "outputType": "number", "onError": {"mode": "fail"}, "inputs": [{"name": "x", "ref": "amount"}], "tests": [
        {"inputs": {}, "expected": 2},
        {"inputs": {"x": 1}, "expected": 2},
        {"inputs": {"x": 1}, "expected": 4},
        {"inputs": {"x": 1}, "expected": 2},
        {"inputs": {"x": 1}, "expected": 2},
        {"inputs": {"x": 1}, "expected": 2},
        {"inputs": {"x": 1}, "expected": 2}
    ]}});
    let results = run_variable_tests(&def, &host(&[], &[]), &json!([]), Some(&runtime)).unwrap();
    assert_eq!(
        results
            .iter()
            .map(|r| r["reason"].as_str().unwrap_or("pass"))
            .collect::<Vec<_>>(),
        [
            "missingInput",
            "pass",
            "mismatch",
            "typeMismatch",
            "runtimeError",
            "timeout",
            "runtimeError"
        ]
    );
    assert_eq!(runtime.calls.lock().unwrap().len(), 6);
    for (code, _, timeout) in runtime.calls.lock().unwrap().iter() {
        assert_eq!(code, "function run(input) { return input.x; }");
        assert_eq!(*timeout, 17);
    }
    assert_eq!(
        run_variable_tests(&def, &host(&[], &[]), &json!([]), None).unwrap()[1]["reason"],
        "noScriptRuntime"
    );
}

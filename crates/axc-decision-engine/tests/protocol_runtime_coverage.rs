//! Focused protocol serialization and QuickJS sandbox/error-path coverage.
//! All interactions use the crate's public API; no fixture changes are needed.

// AxcError is not re-exported by the engine. Include the small protocol module
// against the upstream error contract to exercise its otherwise unreachable
// conversion and generic-error helpers without compiling another engine module.
use axc_decision_engine::{
    Context, EngineError, PROTOCOL_VERSION, axc_issues, canonical_json, definition_hash,
    duration_seconds, expected, integer, is_integer, issue, issue1, protocol_constants, sha,
    sort_issues, unit_seconds, valid_code,
};
#[cfg(feature = "quickjs")]
use axc_decision_engine::{QuickJsRuntime, QuickJsScriptRuntime, ScriptOutcome, ScriptRuntime};
use axc_eval::{AxcError, Issue as AxcIssue, PathItem};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;

#[test]
fn engine_error_conversions_and_issue_mapping() {
    let error = EngineError::from(AxcError::Catalog {
        message: "catalog failure".into(),
    });
    assert_eq!(error.code, "setInvalid");
    let prefix = vec![PathItem::Key("spec".into())];
    for variant in [
        AxcError::Catalog {
            message: "bad catalog".into(),
        },
        AxcError::RecordType {
            field: "score".into(),
            expected: "number".into(),
        },
        AxcError::Sql {
            message: "bad sql".into(),
        },
    ] {
        let detail = variant.to_string();
        assert_eq!(
            axc_issues(variant, prefix.clone()),
            vec![json!({"code":"expressionSyntax","path":["spec"],"params":{"detail":detail}})]
        );
    }
    let issues = vec![
        AxcIssue {
            code: "first".into(),
            path: vec![PathItem::Index(2)],
            params: Some(serde_json::Map::new()),
        },
        AxcIssue {
            code: "second".into(),
            path: vec![],
            params: None,
        },
    ];
    let expected = vec![
        json!({"code":"first","path":["spec",2],"params":{}}),
        json!({"code":"second","path":["spec"],"params":{}}),
    ];
    assert_eq!(
        axc_issues(
            AxcError::ConditionInvalid {
                issues: issues.clone()
            },
            prefix.clone()
        ),
        expected
    );
    assert_eq!(
        axc_issues(AxcError::DecisionInvalid { issues }, prefix),
        expected
    );
}

#[test]
fn protocol_json_and_validation() {
    assert_eq!(PROTOCOL_VERSION, 1);
    let constants = protocol_constants();
    assert_eq!(constants["limits"]["timeoutMs"], json!([1, 1000]));
    assert_eq!(constants["celReserved"].as_array().unwrap().len(), 21);
    assert_eq!(expected(&[]), "");
    assert_eq!(expected(&["string", "number"]), "string|number");

    for (unit, seconds) in [
        ("second", 1.0),
        ("minute", 60.0),
        ("hour", 3600.0),
        ("day", 86400.0),
        ("week", 604800.0),
        ("month", 2592000.0),
        ("quarter", 7776000.0),
        ("year", 31536000.0),
    ] {
        assert_eq!(unit_seconds(unit), Some(seconds));
        assert_eq!(
            duration_seconds(&json!({"count": 2, "unit": unit})),
            Some(2.0 * seconds)
        );
    }
    assert_eq!(unit_seconds("fortnight"), None);
    assert_eq!(duration_seconds(&json!({"count": 2, "unit": "bad"})), None);
    assert_eq!(
        duration_seconds(&json!({"count": "2", "unit": "day"})),
        None
    );
    assert_eq!(duration_seconds(&json!({"count": 2})), None);

    assert_eq!(integer(&json!(i64::MIN)), Some(i64::MIN));
    assert_eq!(integer(&json!(i64::MAX)), Some(i64::MAX));
    assert_eq!(integer(&json!(1.5)), None);
    assert_eq!(integer(&Value::Null), None);
    assert!(is_integer(&json!(-4.0)));
    assert!(!is_integer(&json!(-4.5)));

    for valid in ["aa", "a0", "a_b", &"a".repeat(64)] {
        assert!(valid_code(&json!(valid)), "{valid}");
    }
    for invalid in ["", "a", "Aaa", "0aa", "_aa", "a-b", "true", "let", "éa"] {
        assert!(!valid_code(&json!(invalid)), "{invalid}");
    }
    for invalid in [Value::Null, json!(1), json!(true), json!([])] {
        assert!(!valid_code(&invalid));
    }
    assert!(!valid_code(&json!("a".repeat(65))));

    let error = EngineError::new("customKind", "customCode", "details");
    assert_eq!(error.to_string(), "details");
    assert_eq!(
        error.json(),
        json!({"kind":"customKind","code":"customCode","detail":"details"})
    );
    let input = EngineError::input("badInput", "input detail");
    assert_eq!(input.kind, "engineInput");
    assert_eq!(input.code, "badInput");
    // The standard Error trait object is part of the host-facing API.
    let erased: &dyn Error = &input;
    assert_eq!(erased.to_string(), "input detail");
}

#[test]
fn issue_sorting_and_hashing() {
    let mut issues = vec![
        json!({"code":"z","path":[true],"params":{}}),
        json!({"code":"z","path":["b"],"params":{}}),
        json!({"code":"z","path":[null],"params":{}}),
        json!({"code":"z","path":[1],"params":{}}),
        json!({"code":"z","path":["a",2],"params":{}}),
        json!({"code":"z","path":["a",10],"params":{}}),
        json!({"code":"a","path":["a",10],"params":{"b":2}}),
        json!({"code":"a","path":["a",10],"params":{"b":1}}),
    ];
    sort_issues(&mut issues);
    // A non-array path compares equal to every path (exercised separately below).
    sort_issues(&mut vec![json!({"path":{}}), json!({"path":[]})]);
    // Numbers sort before strings, followed by canonical scalar ordering.
    assert_eq!(issues[0]["path"], json!([1]));
    assert_eq!(issues[1]["path"], json!(["a", 2]));
    assert_eq!(issues[2]["code"], "a");
    assert_eq!(issues[2]["params"], json!({"b":1}));
    assert_eq!(issues[3]["params"], json!({"b":2}));
    assert_eq!(issues[4]["path"], json!(["a", 10]));
    assert_eq!(issues[5]["path"], json!(["b"]));
    assert_eq!(issues[6]["path"], json!([null]));
    assert_eq!(issues[7]["path"], json!([true]));

    assert_eq!(
        issue("nonObject", vec![], json!([1, 2])),
        json!({"code":"nonObject","path":[],"params":{}})
    );
    assert_eq!(
        issue1("withParam", vec![], "value", json!(3)),
        json!({"code":"withParam","path":[],"params":{"value":3}})
    );

    let def = json!({"kind":"trend","spec":{"z":1,"a":2}});
    let mut reordered = def.clone();
    reordered["spec"] = json!({"a":2,"z":1});
    assert_eq!(definition_hash(&def), definition_hash(&reordered));
    assert_ne!(
        definition_hash(&def),
        definition_hash(&json!({"kind":"trend","spec":{}}))
    );
    assert_ne!(
        definition_hash(&def),
        definition_hash(&json!({"kind":"other","spec":{"z":1,"a":2}}))
    );
    assert_eq!(sha(&json!(null)).len(), 64);
    assert_eq!(sha(&json!(null)), sha(&json!(null)));
}

#[test]
fn canonical_number_formats() {
    let cases = [
        (json!(-0.0), "0"),
        (json!(-1.25), "-1.25"),
        (json!(-1e-7), "-1e-7"),
        (json!(1e20), "100000000000000000000"),
        (json!(1e21), "1e+21"),
        (json!(1.23e21), "1.23e+21"),
        (json!(1e-6), "0.000001"),
        (json!(1e-7), "1e-7"),
        (json!(1.2e-7), "1.2e-7"),
        (json!(100.0), "100"),
        (json!(123.456), "123.456"),
    ];
    // Also exercise ryu fixed-point forms with leading fractional zeroes.
    assert!(!canonical_json(&json!(0.1)).is_empty());
    assert!(!canonical_json(&json!(0.0001)).is_empty());
    assert!(!canonical_json(&json!(0.01)).is_empty());
    for (value, text) in cases {
        assert_eq!(canonical_json(&value), text, "{value}");
    }
    assert_eq!(
        canonical_json(&json!({"z":[],"a":{"😀":1,"\u{e000}":2},"b":true,"n":null})),
        "{\"a\":{\"😀\":1,\"\u{e000}\":2},\"b\":true,\"n\":null,\"z\":[]}"
    );
}

#[test]
fn context_duplicate_validation() {
    let host: Value = serde_json::from_str(include_str!("../../../fixtures/host.json")).unwrap();
    let empty = Context::new(&host, &json!([])).unwrap();
    assert!(empty.validate().is_ok());
    assert!(empty.def("missing").is_none());
    assert!(empty.variable_type("missing").is_none());
    assert!(empty.event_fields("missing").is_empty());
    assert!(empty.catalog("missing", &[]).is_object());
    assert!(!empty.available("missing", "missing"));

    // Context fields are public so hosts can deserialize a saved context. Duplicate
    // codes are rejected even when the remaining definition errors also exist.
    let duplicated = json!([
        {"code":"score","kind":"script","spec":{"code":"function run(input) { return 1; }"}},
        {"code":"score","kind":"script","spec":{"code":"function run(input) { return 2; }"}}
    ]);
    let mut context = Context::new(&host, &duplicated).unwrap_or_else(|_| Context {
        host: host.clone(),
        variables: duplicated.as_array().unwrap().clone(),
        defs: BTreeMap::new(),
    });
    let error = context
        .validate()
        .expect_err("duplicate definitions must fail");
    assert_eq!(
        (error.kind.as_str(), error.code.as_str()),
        ("engineInput", "definitionsInvalid")
    );
    assert!(error.detail.contains("duplicate"), "{}", error.detail);

    // Validate each saved definition independently, not just as part of a catalog.
    context.variables = vec![json!({"code":"broken","kind":"unknown","spec":{}})];
    assert!(context.validate().is_err());
}

#[cfg(feature = "quickjs")]
#[test]
fn runtime_success_and_limits() {
    let runtime = QuickJsScriptRuntime::new();
    assert_eq!(runtime.memory_limit_bytes, 16 * 1024 * 1024);
    assert_eq!(runtime.stack_size_bytes, 256 * 1024);
    let unlimited = runtime
        .clone()
        .with_memory_limit(0)
        .with_stack_size(1024 * 1024);
    assert_eq!(unlimited.memory_limit_bytes, 0);
    assert_eq!(unlimited.stack_size_bytes, 1024 * 1024);
    let alias: QuickJsRuntime = unlimited;
    let outcome = alias
        .run(
            "function run(input) { return {a: [1, true, null, input], b: 'x'}; }",
            &json!({"n":2}),
            100,
        )
        .unwrap();
    match outcome {
        ScriptOutcome::Ok { value, elapsed_ms } => {
            assert_eq!(value, json!({"a":[1,true,null,{"n":2}],"b":"x"}));
            assert!(elapsed_ms < 1000);
        }
        other => panic!("expected success, got {other:?}"),
    }

    // A memory limit turns allocation failure into a normal Error outcome.
    let limited = QuickJsScriptRuntime::new().with_memory_limit(1024 * 1024);
    let outcome = limited
        .run(
            "function run(input) { let a = []; while (true) a.push('x'.repeat(10000)); }",
            &json!({}),
            1000,
        )
        .unwrap();
    assert!(
        matches!(outcome, ScriptOutcome::Error { .. }),
        "{outcome:?}"
    );
}

#[cfg(feature = "quickjs")]
fn assert_runtime_error(runtime: &QuickJsScriptRuntime, code: &str, message: &str) {
    let outcome = runtime.run(code, &json!({}), 1000).unwrap();
    match outcome {
        ScriptOutcome::Error { error, elapsed_ms } => {
            assert!(
                error.contains(message),
                "expected {message:?} for {code}, got {error:?}"
            );
            assert!(elapsed_ms < 2000);
        }
        other => panic!("expected Error containing {message:?} for {code}, got {other:?}"),
    }
}

#[cfg(feature = "quickjs")]
#[test]
fn runtime_script_errors() {
    let runtime = QuickJsScriptRuntime::new();
    assert_runtime_error(
        &runtime,
        "function run( {",
        "script compilation/execution error",
    );
    assert_runtime_error(
        &runtime,
        "throw new Error('top-level');",
        "script compilation/execution error",
    );
    assert_runtime_error(
        &runtime,
        "const notRun = 1;",
        "script must define function run(input)",
    );
    assert_runtime_error(
        &runtime,
        "const run = 1;",
        "script must define function run(input)",
    );
    assert_runtime_error(
        &runtime,
        "function run(input) { throw new Error('boom'); }",
        "script runtime error",
    );
    assert_runtime_error(
        &runtime,
        "function run(input) { return Promise.resolve(1); }",
        "asynchronous script results are not supported",
    );
    assert_runtime_error(
        &runtime,
        "function run(input) {}",
        "script result is not JSON serializable",
    );
}

#[cfg(feature = "quickjs")]
#[test]
fn runtime_rejects_non_json_results() {
    let runtime = QuickJsScriptRuntime::new();
    for expression in ["NaN", "Infinity", "-Infinity", "{x: NaN}", "[1, Infinity]"] {
        assert_runtime_error(
            &runtime,
            &format!("function run(input) {{ return {expression}; }}"),
            "script result is not JSON serializable",
        );
    }
    for expression in [
        "undefined",
        "function() {}",
        "Symbol('x')",
        "1n",
        "{x: undefined}",
        "{x: function() {}}",
        "[Symbol('x')]",
        "1n",
    ] {
        assert_runtime_error(
            &runtime,
            &format!("function run(input) {{ return {expression}; }}"),
            "script result is not JSON serializable",
        );
    }
    // Cycles also fail QuickJS stringify and must not panic or hang.
    assert_runtime_error(
        &runtime,
        "function run(input) { const x = {}; x.self = x; return x; }",
        "script result is not JSON serializable",
    );
}

#[cfg(feature = "quickjs")]
#[test]
fn runtime_sandbox_bindings() {
    let runtime = QuickJsScriptRuntime::new();
    let names = [
        "require",
        "process",
        "Deno",
        "Bun",
        "load",
        "read",
        "write",
        "readbuffer",
        "writebuffer",
        "os",
        "std",
        "setTimeout",
        "setInterval",
        "fetch",
        "XMLHttpRequest",
        "WebSocket",
        "console",
        "print",
        "scriptArgs",
        "Worker",
    ];
    let checks = names
        .iter()
        .map(|name| {
            format!(
                "typeof {name} === 'function' && Object.getOwnPropertyDescriptor(globalThis, '{name}').writable === false && Object.getOwnPropertyDescriptor(globalThis, '{name}').configurable === false"
            )
        })
        .collect::<Vec<_>>()
        .join(" && ");
    let code = format!("function run(input) {{ return {checks}; }}");
    let outcome = runtime.run(&code, &json!({}), 1000).unwrap();
    assert!(
        matches!(outcome, ScriptOutcome::Ok { ref value, .. } if *value == json!(true)),
        "{outcome:?}"
    );

    assert_runtime_error(
        &runtime,
        "function run(input) { return Date(); }",
        "script runtime error",
    );
    for expression in [
        "Date.now()",
        "Date.UTC()",
        "Date.parse()",
        "Math.random()",
        "require('fs')",
        "process.exit()",
        "Deno.readFile('/etc/passwd')",
        "Bun.file('/etc/passwd')",
        "load('/etc/passwd')",
        "read('/etc/passwd')",
        "write('/etc/passwd', '')",
        "readbuffer('/etc/passwd')",
        "writebuffer('/etc/passwd', '')",
        "os.platform()",
        "std.loadFile('/etc/passwd')",
        "setTimeout(() => {}, 0)",
        "setInterval(() => {}, 1)",
        "fetch('https://example.com')",
        "new XMLHttpRequest()",
        "new WebSocket('ws://example.com')",
        "console.log('x')",
        "print('x')",
        "new Worker('x')",
    ] {
        assert_runtime_error(
            &runtime,
            &format!("function run(input) {{ return {expression}; }}"),
            "script runtime error",
        );
    }
}

#[cfg(feature = "quickjs")]
#[test]
fn runtime_timeout() {
    let outcome = QuickJsScriptRuntime::new()
        .run("function run(input) { for (;;) {} }", &json!({}), 2)
        .unwrap();
    assert!(
        matches!(outcome, ScriptOutcome::Timeout { elapsed_ms } if elapsed_ms >= 1),
        "{outcome:?}"
    );
}
#[test]
fn script_host_replies_map_status_and_round_elapsed_up() {
    use axc_decision_engine::ScriptOutcome;
    use serde_json::json;
    let ok = ScriptOutcome::from_reply(&json!({"status":"ok","value":[1],"elapsedMs":1.2}));
    assert!(matches!(ok, ScriptOutcome::Ok { ref value, elapsed_ms: 2 } if *value == json!([1])));
    assert!(matches!(
        ScriptOutcome::from_reply(&json!({"status":"timeout","elapsedMs":-3})),
        ScriptOutcome::Timeout { elapsed_ms: 0 }
    ));
    assert!(matches!(
        ScriptOutcome::from_reply(&json!({"status":"error","error":"boom","elapsedMs":"7"})),
        ScriptOutcome::Error { ref error, elapsed_ms: 0 } if error == "boom"
    ));
    assert!(matches!(
        ScriptOutcome::from_reply(&json!({"elapsedMs":5})),
        ScriptOutcome::Error { ref error, elapsed_ms: 5 } if error == "script runtime error"
    ));
}

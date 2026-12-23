use super::*;
use serde_json::json;
#[test]
fn quickjs_runs_and_times_out() {
    let runtime = QuickJsScriptRuntime::default();
    let ok = runtime
        .run(
            "function run(input) { return { twice: input.n * 2 }; }",
            &json!({"n": 3}),
            100,
        )
        .unwrap();
    assert!(matches!(ok, ScriptOutcome::Ok { value, .. } if value == json!({"twice": 6})));
    let timeout = runtime
        .run("function run(input) { while (true) {} }", &json!({}), 5)
        .unwrap();
    assert!(matches!(timeout, ScriptOutcome::Timeout { .. }));
}

#[test]
fn quickjs_blocks_clock_and_randomness() {
    let runtime = QuickJsScriptRuntime::default();
    assert!(matches!(
        runtime
            .run(
                "function run(input) { return Date.now(); }",
                &json!({}),
                100
            )
            .unwrap(),
        ScriptOutcome::Error { .. }
    ));
    assert!(matches!(
        runtime
            .run(
                "function run(input) { return Math.random(); }",
                &json!({}),
                100
            )
            .unwrap(),
        ScriptOutcome::Error { .. }
    ));
}
#[test]
fn quickjs_script_error_shapes() {
    let runtime = QuickJsScriptRuntime::default();
    for code in [
        "function run(input) {",
        "const x = 1;",
        "function run(input) { throw new Error('x'); }",
        "function run(input) { return Promise.resolve(1); }",
        "function run(input) { return undefined; }",
        "function run(input) { return NaN; }",
        "function run(input) { return function() {}; }",
        "function run(input) { return 1n; }",
    ] {
        assert!(
            matches!(
                runtime.run(code, &json!({}), 100).unwrap(),
                ScriptOutcome::Error { .. }
            ),
            "{code}"
        );
    }
}

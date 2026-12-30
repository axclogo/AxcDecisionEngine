//! Protocol acceptance fixtures shared by the Rust, Python and WASM bindings.
//!
//! Expected values are compared as RFC 8785/JCS.  The only intentionally opaque
//! value is a paused step's `state`: the protocol requires it to exist and be
//! self-contained, but does not define its internal shape.

use axc_decision_engine::{
    ScriptOutcome, ScriptRuntime, compile, decide, default_max_lag, definition_hash,
    detect_dependency_cycles, plan, protocol_constants, resume, run_variable_tests,
    trend_from_periods, trend_from_series, validate_host,
};
use serde_json::{Map, Value, json};

fn validate_variable(def: &Value, host: &Value, variables: &Value) -> Vec<Value> {
    axc_decision_engine::validate_variable(def, host, variables).unwrap()
}
fn variable_dependencies(def: &Value, host: &Value, variables: &Value) -> Value {
    axc_decision_engine::variable_dependencies(def, host, variables).unwrap()
}
fn strategy_dependencies(strategy: &Value, host: &Value, variables: &Value) -> Value {
    axc_decision_engine::strategy_dependencies(strategy, host, variables).unwrap()
}
fn variable_json_schema(host: &Value) -> Value {
    axc_decision_engine::variable_json_schema(host).unwrap()
}
fn build_catalog(host: &Value, variables: &Value, event: &str, earlier: &[String]) -> Value {
    axc_decision_engine::build_catalog(host, variables, event, earlier).unwrap()
}
fn validate_decision_set(set: &Value, host: &Value, variables: &Value) -> Vec<Value> {
    axc_decision_engine::validate_decision_set(set, host, variables).unwrap()
}
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn load(path: impl AsRef<Path>) -> Value {
    let path = path.as_ref();
    serde_json::from_str(
        &fs::read_to_string(path)
            .unwrap_or_else(|error| panic!("read fixture {}: {error}", path.display())),
    )
    .unwrap_or_else(|error| panic!("parse fixture {}: {error}", path.display()))
}

/// JCS uses UTF-16 code-unit ordering for object keys.  serde_json's numeric
/// representation is the shortest round-trip representation required by JCS.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        format!(
                            "{}:{canonical}",
                            serde_json::to_string(key).expect("JSON object key"),
                            canonical = canonical(value)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Number(number) => {
            if let Some(value) = number.as_f64() {
                if value == 0.0 {
                    return "0".to_owned();
                }
                if value.fract() == 0.0 && value.abs() < 1e21 {
                    return format!("{value:.0}");
                }
            }
            number.to_string()
        }
        _ => serde_json::to_string(value).expect("JSON scalar"),
    }
}

fn assert_json(context: &str, actual: &Value, expected: &Value) {
    assert_eq!(
        canonical(actual),
        canonical(expected),
        "{context}\nactual: {}\nexpected: {}",
        serde_json::to_string_pretty(actual).expect("pretty actual"),
        serde_json::to_string_pretty(expected).expect("pretty expected")
    );
}

/// A script runtime backed by the fixture's ordered per-variable return queue.
/// Passing no `scriptStubs` deliberately constructs no runtime at all, which is
/// how the shared fixtures exercise `noScriptRuntime`.
struct ScriptStubs {
    outcomes: BTreeMap<String, Mutex<VecDeque<ScriptOutcome>>>,
    variable_by_source: BTreeMap<String, String>,
}

impl ScriptStubs {
    fn new(value: Option<&Value>, variables: &Value) -> Option<Self> {
        let value = value?;
        let mut outcomes = BTreeMap::new();
        let mut variable_by_source = BTreeMap::new();
        for variable in variables.as_array().expect("variables array") {
            if variable["kind"] == "script" {
                let source = variable["spec"]["code"].as_str().expect("script source");
                let variable = variable["code"].as_str().expect("script variable code");
                assert!(
                    variable_by_source
                        .insert(source.to_owned(), variable.to_owned())
                        .is_none(),
                    "script fixture sources must be unique per variable: {source}"
                );
            }
        }
        for (code, returns) in value.as_object().expect("scriptStubs object") {
            let queue = returns
                .as_array()
                .unwrap_or_else(|| panic!("scriptStubs[{code}] must be an array"))
                .iter()
                .map(|value| {
                    let elapsed_ms = value["elapsedMs"]
                        .as_f64()
                        .filter(|elapsed| elapsed.is_finite() && *elapsed >= 0.0)
                        .map(|elapsed| elapsed.ceil().min(u64::MAX as f64) as u64)
                        .unwrap_or(0);
                    match value["status"].as_str().expect("script stub status") {
                        "ok" => ScriptOutcome::Ok {
                            value: value["value"].clone(),
                            elapsed_ms,
                        },
                        "error" => ScriptOutcome::Error {
                            error: value["error"].as_str().expect("script error").to_owned(),
                            elapsed_ms,
                        },
                        "timeout" => ScriptOutcome::Timeout { elapsed_ms },
                        other => panic!("unknown script stub status {other}"),
                    }
                })
                .collect();
            outcomes.insert(code.clone(), Mutex::new(queue));
        }
        Some(Self {
            outcomes,
            variable_by_source,
        })
    }

    fn assert_consumed(&self, context: &str) {
        for (code, queue) in &self.outcomes {
            assert!(
                queue.lock().expect("script stub lock").is_empty(),
                "{context}: unused scriptStubs returns for {code}"
            );
        }
    }
}

impl ScriptRuntime for ScriptStubs {
    fn run(&self, source: &str, _input: &Value, _timeout_ms: u64) -> Result<ScriptOutcome, String> {
        let variable = self
            .variable_by_source
            .get(source)
            .unwrap_or_else(|| panic!("no scriptStubs variable for source {source}"));
        let queue = self
            .outcomes
            .get(variable)
            .unwrap_or_else(|| panic!("no scriptStubs queue for variable {variable}"));
        queue
            .lock()
            .expect("script stub lock")
            .pop_front()
            .ok_or_else(|| format!("scriptStubs queue exhausted for variable {variable}"))
    }
}

fn without_state(step: &Value) -> Value {
    let mut normalized = step.clone();
    if let Some(object) = normalized.as_object_mut() {
        object.remove("state");
    }
    normalized
}

fn assert_step(context: &str, actual: &Value, expected: &Value) {
    if let Some(error) = expected.get("error") {
        assert!(
            actual.get("error").is_some(),
            "{context}: expected engine error {error}, got {actual}"
        );
        assert_eq!(
            actual["error"]["kind"], error["kind"],
            "{context}: error kind"
        );
        assert_eq!(
            actual["error"]["code"], error["code"],
            "{context}: error code"
        );
        // EngineError.detail is explicitly human-readable and is not part of
        // the stable machine contract.  It must still be present and nonempty.
        assert!(
            actual["error"]["detail"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{context}: engine error detail must be a nonempty string"
        );
        return;
    }
    if expected.get("status") == Some(&Value::String("paused".to_owned())) {
        assert_eq!(actual["status"], "paused", "{context}: step status");
        assert!(
            actual["state"].is_object(),
            "{context}: paused state must exist"
        );
    }
    assert_json(context, &without_state(actual), &without_state(expected));
}

fn assert_compile(context: &str, actual: &Value, expected: &Value) {
    assert_eq!(
        actual["status"], expected["status"],
        "{context}: compile status\nactual: {actual}\nexpected: {expected}"
    );
    match expected["status"].as_str() {
        Some("ok") => {
            // `compiled` is deliberately opaque in the protocol.  Successful
            // compile fixtures freeze status and leave its internals to the
            // implementation; plan/decide verify every observable field.
            assert!(
                actual["compiled"].is_object(),
                "{context}: compiled must exist"
            );
            assert!(
                actual["compiled"]["setVersion"]
                    .as_str()
                    .is_some_and(|s| s.len() == 64),
                "{context}: compiled.setVersion must be a SHA-256 hex string"
            );
        }
        Some("invalid") => assert_json(context, &actual["issues"], &expected["issues"]),
        _ => panic!("{context}: invalid compile expectation"),
    }
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("string array")
        .iter()
        .map(|v| v.as_str().expect("string item").to_owned())
        .collect()
}

fn run_case(case: &Value, reproduce: bool) -> Vec<String> {
    let name = case["name"].as_str().expect("decision fixture name");
    let host = case
        .get("host")
        .cloned()
        .unwrap_or_else(|| load(fixture_dir().join("host.json")));
    let variables = &case["variables"];
    let set = &case["set"];
    let context = format!("decide/{name}");
    let mut compiled = None;
    let mut state = None;
    let mut observations = Vec::new();

    for (index, step) in case["steps"]
        .as_array()
        .expect("steps array")
        .iter()
        .enumerate()
    {
        let step_context = format!(
            "{context} step {index} ({})",
            step["op"].as_str().unwrap_or("?")
        );
        let stubs = ScriptStubs::new(step.get("scriptStubs"), variables);
        let runtime = stubs.as_ref().map(|s| s as &dyn ScriptRuntime);
        let actual = match step["op"].as_str().expect("step op") {
            "compile" => {
                if step["expect"]["status"] == "invalid" {
                    assert_json(
                        &step_context,
                        &json!(validate_decision_set(set, &host, variables)),
                        &step["expect"]["issues"],
                    );
                }
                let result = compile(set, &host, variables).unwrap_or_else(|error| {
                    panic!("{step_context}: unexpected engine error {}", error.json())
                });
                assert_compile(&step_context, &result, &step["expect"]);
                if result["status"] == "ok" {
                    compiled = Some(result["compiled"].clone());
                }
                result
            }
            "plan" => {
                let args = &step["args"];
                plan(
                    compiled.as_ref().expect("plan requires successful compile"),
                    args["eventCode"].as_str().expect("eventCode"),
                    args["eventId"].as_str().expect("eventId"),
                    &args["eventRecord"],
                )
                .unwrap_or_else(|error| json!({"error": error.json()}))
            }
            "decide" => decide(
                compiled
                    .as_ref()
                    .expect("decide requires successful compile"),
                &step["args"],
                runtime,
            )
            .unwrap_or_else(|error| json!({"error": error.json()})),
            "resume" => resume(
                compiled
                    .as_ref()
                    .expect("resume requires successful compile"),
                state.as_ref().expect("resume requires paused state"),
                &step["replies"],
                runtime,
            )
            .unwrap_or_else(|error| json!({"error": error.json()})),
            other => panic!("{step_context}: unknown op {other}"),
        };
        if let Some(stubs) = &stubs {
            stubs.assert_consumed(&step_context);
        }
        if actual["status"] == "paused" {
            state = Some(actual["state"].clone());
        }
        if step["op"] != "compile" {
            assert_step(&step_context, &actual, &step["expect"]);
        }
        observations.push(canonical(&without_state(&actual)));

        if reproduce && matches!(step["op"].as_str(), Some("decide" | "resume")) {
            // Fresh queues make this a true second execution, including scripts.
            let stubs = ScriptStubs::new(step.get("scriptStubs"), variables);
            let runtime = stubs.as_ref().map(|s| s as &dyn ScriptRuntime);
            let repeated = match step["op"].as_str().expect("op") {
                "decide" => decide(compiled.as_ref().expect("compiled"), &step["args"], runtime)
                    .unwrap_or_else(|error| json!({"error": error.json()})),
                _ => resume(
                    compiled.as_ref().expect("compiled"),
                    state.as_ref().expect("paused state"),
                    &step["replies"],
                    runtime,
                )
                .unwrap_or_else(|error| json!({"error": error.json()})),
            };
            if let Some(stubs) = &stubs {
                stubs.assert_consumed(&step_context);
            }
            assert_eq!(
                canonical(&without_state(&repeated)),
                *observations.last().expect("observation"),
                "{step_context}: repeated execution was not byte-identical"
            );
        }
    }
    observations
}

#[test]
fn protocol_tables() {
    let root = fixture_dir();
    assert_json(
        "PROTOCOL_CONSTANTS",
        &protocol_constants(),
        &load(root.join("constants.json")),
    );
    assert_eq!(axc_decision_engine::PROTOCOL_VERSION, 1);

    let codes = load(root.join("issue-codes.json"));
    assert!(codes.as_object().is_some_and(|m| !m.is_empty()));
    for (code, definition) in codes.as_object().expect("issue code table") {
        assert!(definition["params"].is_array(), "issue code {code} params");
    }
}

#[test]
fn issue_code_table_matches_guide_section_8() {
    let expected = [
        ("type", vec!["expected"]),
        ("required", vec![]),
        ("unknownKey", vec!["key"]),
        ("tooLong", vec!["max"]),
        ("outOfRange", vec!["min", "max"]),
        ("pattern", vec!["rule"]),
        ("duplicate", vec!["value"]),
        ("unknownKind", vec!["kind"]),
        ("unknownEvent", vec!["event"]),
        ("unknownField", vec!["field"]),
        ("fieldNotShared", vec!["field"]),
        ("unknownAggregation", vec!["value"]),
        ("targetNotAllowed", vec![]),
        ("targetType", vec!["expected"]),
        ("windowNotAllowed", vec!["value"]),
        ("unknownUnit", vec!["value"]),
        ("seriesPoints", vec!["points", "min", "max"]),
        ("periodOverlap", vec![]),
        ("trendNeedsNumber", vec!["value"]),
        ("maxLagTooLong", vec!["limit"]),
        ("maxLagNotAllowed", vec![]),
        ("noChannel", vec!["fastest"]),
        ("unknownProvider", vec!["value"]),
        ("providerConfig", vec!["key"]),
        ("defaultValueType", vec!["expected"]),
        ("expressionSyntax", vec!["detail"]),
        ("unknownReference", vec!["name"]),
        ("scriptEntry", vec![]),
        ("testsRequired", vec![]),
        ("reservedWord", vec!["value"]),
        ("reservedPrefix", vec!["value"]),
        ("namePrefixConflict", vec!["name", "other"]),
        ("dependencyCycle", vec!["cycle"]),
        ("duplicateStrategy", vec!["value"]),
        ("modeMismatch", vec!["key"]),
        ("emptyOutputs", vec![]),
        ("labelInvalid", vec!["value"]),
        ("unknownDecisionLevel", vec!["value"]),
        ("frequencyKeyField", vec!["field"]),
        ("variableNotOnEvent", vec!["variable", "field"]),
    ];
    let pass_through = [
        "empty",
        "combinator",
        "tooDeep",
        "negationDisabled",
        "unknownOperator",
        "fieldRefRequired",
        "fieldRefInvalid",
        "rangeLength",
        "rangeOrder",
        "option",
        "date",
        "datetime",
        "regex",
        "outputName",
        "jsonPath",
        "inputField",
        "missingOutput",
        "requestMismatch",
        "reservedField",
    ];
    let table = load(fixture_dir().join("issue-codes.json"));
    for (code, params) in &expected {
        assert_eq!(
            table[*code]["params"],
            json!(params),
            "guide issue code {code}"
        );
    }
    for (code, definition) in table.as_object().unwrap() {
        assert!(
            expected.iter().any(|(expected, _)| expected == code)
                || pass_through.contains(&code.as_str()),
            "issue code {code} is not in guide §8"
        );
        assert!(definition["params"].is_array());
    }
}

#[test]
fn variable_json_schema_is_draft_2020_12_with_five_kinds() {
    let host = load(fixture_dir().join("host.json"));
    let schema = variable_json_schema(&host);
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(schema["oneOf"].as_array().expect("schema oneOf").len(), 5);
}

#[test]
fn host_validation_fixtures() {
    for case in load(fixture_dir().join("host-validation.json"))
        .as_array()
        .expect("host cases")
    {
        let name = case["name"].as_str().expect("host case name");
        assert_json(name, &json!(validate_host(&case["host"])), &case["issues"]);
    }
}

#[test]
fn variable_validation_fixtures() {
    let default_host = load(fixture_dir().join("host.json"));
    let cases = load(fixture_dir().join("variables.json"));
    let mut covered = BTreeSet::new();
    for case in cases.as_array().expect("variable cases") {
        let name = case["name"].as_str().expect("variable case name");
        let host = case.get("host").unwrap_or(&default_host);
        let variables = case.get("variables").cloned().unwrap_or_else(|| json!([]));
        let actual = validate_variable(&case["def"], host, &variables);
        assert_json(name, &json!(actual), &case["issues"]);
        for code in actual.iter().filter_map(|issue| issue["code"].as_str()) {
            covered.insert(code.to_owned());
        }
    }
    for case in load(fixture_dir().join("host-validation.json"))
        .as_array()
        .expect("host cases")
    {
        for code in case["issues"]
            .as_array()
            .expect("issues")
            .iter()
            .filter_map(|issue| issue["code"].as_str())
        {
            covered.insert(code.to_owned());
        }
    }
    let core: BTreeSet<String> = "type required unknownKey tooLong outOfRange pattern duplicate unknownKind unknownEvent unknownField fieldNotShared unknownAggregation targetNotAllowed targetType windowNotAllowed unknownUnit seriesPoints periodOverlap trendNeedsNumber maxLagTooLong maxLagNotAllowed noChannel unknownProvider providerConfig defaultValueType expressionSyntax unknownReference scriptEntry testsRequired reservedWord reservedPrefix namePrefixConflict duplicateStrategy modeMismatch emptyOutputs labelInvalid unknownDecisionLevel frequencyKeyField variableNotOnEvent"
        .split_whitespace().map(str::to_owned).collect();
    // Decision-set-only codes are covered by the compile fixtures below.  All
    // variable/host codes must have at least one positive trigger here.
    let decision_only: BTreeSet<String> = "duplicateStrategy modeMismatch emptyOutputs labelInvalid unknownDecisionLevel frequencyKeyField variableNotOnEvent"
        .split_whitespace().map(str::to_owned).collect();
    let missing: Vec<_> = core
        .difference(&decision_only)
        .filter(|code| !covered.contains(*code))
        .collect();
    assert!(
        missing.is_empty(),
        "variable fixtures missing issue triggers: {missing:?}"
    );
}

#[test]
fn dependency_hash_catalog_and_max_lag_fixtures() {
    let host = load(fixture_dir().join("host.json"));
    let mut cycle_covered = false;
    for case in load(fixture_dir().join("dependencies.json"))
        .as_array()
        .expect("dependency cases")
    {
        let name = case["name"].as_str().expect("dependency case name");
        if let Some(expected) = case.get("expectError") {
            assert_eq!(
                axc_decision_engine::variable_dependencies(&case["def"], &host, &case["variables"])
                    .unwrap_err()
                    .code,
                expected.as_str().unwrap(),
                "{name}"
            );
        } else {
            assert_json(
                &format!("{name} dependencies"),
                &variable_dependencies(&case["def"], &host, &case["variables"]),
                &case["expect"],
            );
        }
        assert_eq!(
            definition_hash(&case["def"]),
            case["definitionHash"].as_str().expect("definitionHash"),
            "{name}: definition hash"
        );
        assert_json(
            &format!("{name} default maxLag"),
            &json!(default_max_lag(&case["def"])),
            &case["defaultMaxLag"],
        );
        if let Some(strategy) = case.get("strategy") {
            assert_json(
                &format!("{name} strategy dependencies"),
                &strategy_dependencies(strategy, &host, &case["variables"]),
                &case["expectStrategy"],
            );
        }
        if let Some(cycle) = case.get("cycleExpect") {
            cycle_covered = true;
            assert_json(
                &format!("{name} dependency cycle"),
                &json!(detect_dependency_cycles(&host, &case["variables"])),
                cycle,
            );
        }
        if let Some(catalog) = case.get("catalog") {
            let actual = build_catalog(
                &host,
                &case["variables"],
                catalog["eventCode"].as_str().expect("catalog event"),
                &strings(&catalog["earlierStrategies"]),
            );
            let mut fields = actual["fields"]
                .as_array()
                .expect("catalog fields")
                .iter()
                .map(|field| {
                    field["name"]
                        .as_str()
                        .expect("catalog field name")
                        .to_owned()
                })
                .collect::<Vec<_>>();
            fields.sort();
            assert_eq!(
                fields,
                strings(&catalog["expectFields"]),
                "{name}: catalog fields"
            );
        }
    }
    assert!(cycle_covered, "missing dependencyCycle fixture");
}

#[test]
fn trend_algorithm_fixtures() {
    for case in load(fixture_dir().join("trend.json"))
        .as_array()
        .expect("trend cases")
    {
        let name = case["name"].as_str().expect("trend case name");
        let args = &case["args"];
        let actual = match case["fn"].as_str().expect("trend fn") {
            "series" => trend_from_series(
                args["algorithm"].as_str().expect("algorithm"),
                &args["points"]
                    .as_array()
                    .expect("points")
                    .iter()
                    .map(|point| point.as_f64().expect("number point"))
                    .collect::<Vec<_>>(),
                &args["thresholds"],
                args["minTotal"].as_i64().expect("minTotal"),
            )
            .unwrap_or_else(|error| panic!("{name}: {error}")),
            "periods" => trend_from_periods(
                args["current"].as_f64().expect("current"),
                args["previous"].as_f64().expect("previous"),
                &args["thresholds"],
                args["minTotal"].as_i64().expect("minTotal"),
            )
            .unwrap_or_else(|error| panic!("{name}: {error}")),
            other => panic!("{name}: unknown trend fn {other}"),
        };
        assert_json(name, &actual, &case["expect"]);
    }
}

#[test]
fn variable_test_fixtures() {
    let default_host = load(fixture_dir().join("host.json"));
    for case in load(fixture_dir().join("tests.json"))
        .as_array()
        .expect("test cases")
    {
        let name = case["name"].as_str().expect("variable test name");
        let host = case.get("host").unwrap_or(&default_host);
        let stubs = ScriptStubs::new(case.get("scriptStubs"), &json!([case["def"].clone()]));
        let runtime = stubs.as_ref().map(|s| s as &dyn ScriptRuntime);
        let actual = run_variable_tests(&case["def"], host, &json!([]), runtime)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        if let Some(stubs) = &stubs {
            stubs.assert_consumed(name);
        }
        assert_json(name, &json!(actual), &case["expect"]);
    }
}

fn decide_fixture_paths() -> Vec<PathBuf> {
    let directory = fixture_dir().join("decide");
    let mut paths = fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("read {}: {error}", directory.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect::<Vec<_>>();
    // Exercise source-independent execution fixtures first so a variable-layer
    // regression does not hide plugin/branch/frequency failures.
    paths.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    paths.sort_by_key(|path| {
        let case = load(path);
        case["variables"]
            .as_array()
            .is_some_and(|variables| !variables.is_empty())
    });
    paths
}

#[test]
fn decision_fixtures() {
    let mut names = BTreeSet::new();
    let mut failures = Vec::new();
    for path in decide_fixture_paths() {
        let case = load(&path);
        let name = case["name"].as_str().expect("decision fixture name");
        assert!(
            names.insert(name.to_owned()),
            "duplicate decision fixture {name}"
        );
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_case(&case, false)))
            .is_err()
        {
            failures.push(name.to_owned());
        }
    }
    assert!(names.len() >= 40, "expected comprehensive decide fixtures");
    assert!(
        failures.is_empty(),
        "{} of {} decide fixtures failed: {failures:?}",
        failures.len(),
        names.len()
    );
}

#[test]
fn dependency_completeness() {
    let case = load(fixture_dir().join("decide/dependency-completeness.json"));
    let observations = run_case(&case, false);
    assert_eq!(
        observations.len(),
        3,
        "completeness fixture should compile, plan, decide"
    );
    let plan = &case["steps"][1]["expect"];
    let input = &case["steps"][2]["args"];
    let compiled = compile(&case["set"], &case["host"], &case["variables"])
        .expect("compile")
        .clone();
    let compiled = &compiled["compiled"];

    // With only plan-provided fields/variables, no fieldMissing/unavailable may occur.
    let baseline = decide(compiled, input, None).expect("baseline decide");
    let result = &baseline["result"];
    assert!(
        !result["strategies"]
            .as_array()
            .expect("strategies")
            .iter()
            .any(|s| s["conclusion"] == "error")
    );
    assert!(
        !result["variables"]
            .as_array()
            .expect("variables")
            .iter()
            .any(|v| v["reason"] == "unavailable")
    );

    let expected_field_strategies = &case["fieldStrategies"];
    for field in plan["fields"].as_array().expect("plan fields") {
        let field = field.as_str().expect("field name");
        let mut reduced = input.clone();
        reduced["snapshot"]["fields"]
            .as_object_mut()
            .expect("fields")
            .remove(field);
        let actual = decide(compiled, &reduced, None).expect("reduced-field decide");
        let errors = actual["result"]["strategies"]
            .as_array()
            .expect("strategies")
            .iter()
            .filter(|s| s["conclusion"] == "error" && s["reason"]["code"] == "fieldMissing")
            .map(|s| s["code"].as_str().expect("strategy code").to_owned())
            .collect::<Vec<_>>();
        assert!(
            !errors.is_empty(),
            "removing plan field {field} did not produce fieldMissing"
        );
        if let Some(expected) = expected_field_strategies
            .get(field)
            .and_then(Value::as_array)
        {
            for strategy in expected.iter().filter_map(Value::as_str) {
                assert!(
                    errors.iter().any(|code| code == strategy),
                    "removing {field}: expected {strategy} fieldMissing, got {errors:?}"
                );
            }
        }
    }

    for sourced in plan["variables"].as_array().expect("plan variables") {
        let code = sourced["code"].as_str().expect("variable code");
        let mut reduced = input.clone();
        reduced["snapshot"]["variables"]
            .as_object_mut()
            .expect("variables")
            .remove(code);
        let actual = decide(compiled, &reduced, None).expect("reduced-variable decide");
        let variable = actual["result"]["variables"]
            .as_array()
            .expect("variables")
            .iter()
            .find(|v| v["code"] == code)
            .unwrap_or_else(|| panic!("missing variable record {code}"));
        assert_eq!(
            variable["state"], "failed",
            "removing {code} must fail the variable"
        );
        assert_eq!(variable["reason"], "unavailable", "removing {code} reason");
    }
}

#[test]
fn dependency_completeness_all_kinds() {
    let case = load(fixture_dir().join("decide/dependency-completeness-all-kinds.json"));
    assert_eq!(case["dependencyCompleteness"], true);
    let observations = run_case(&case, false);
    assert_eq!(observations.len(), 3);
    let host = case
        .get("host")
        .cloned()
        .unwrap_or_else(|| load(fixture_dir().join("host.json")));
    let compiled = compile(&case["set"], &host, &case["variables"]).unwrap();
    let compiled = &compiled["compiled"];
    let plan = &case["steps"][1]["expect"];
    let input = &case["steps"][2]["args"];
    let stubs = ScriptStubs::new(case["steps"][2].get("scriptStubs"), &case["variables"]).unwrap();
    let baseline = decide(compiled, input, Some(&stubs)).unwrap();
    assert!(baseline.get("result").is_some(), "{baseline}");
    assert!(
        baseline["result"]["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["conclusion"] != "error")
    );
    assert!(
        baseline["result"]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["reason"] != "unavailable")
    );
    stubs.assert_consumed("all-kinds baseline");

    for field in plan["fields"].as_array().unwrap() {
        let field = field.as_str().unwrap();
        let mut reduced = input.clone();
        reduced["snapshot"]["fields"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        let stubs =
            ScriptStubs::new(case["steps"][2].get("scriptStubs"), &case["variables"]).unwrap();
        let actual = decide(compiled, &reduced, Some(&stubs)).unwrap();
        let failed = actual["result"]["strategies"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| {
                s["conclusion"] == "error"
                    && matches!(
                        s["reason"]["code"].as_str(),
                        Some("fieldMissing" | "dependencyFailed")
                    )
            })
            || actual["result"]["variables"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["state"] == "failed");
        assert!(
            failed,
            "removing {field} did not fail a dependent strategy or variable"
        );
    }
    for sourced in plan["variables"].as_array().unwrap() {
        let code = sourced["code"].as_str().unwrap();
        let mut reduced = input.clone();
        reduced["snapshot"]["variables"]
            .as_object_mut()
            .unwrap()
            .remove(code);
        let stubs =
            ScriptStubs::new(case["steps"][2].get("scriptStubs"), &case["variables"]).unwrap();
        let actual = decide(compiled, &reduced, Some(&stubs)).unwrap();
        let variable = actual["result"]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["code"] == code)
            .unwrap();
        assert_eq!(variable["state"], "failed");
        assert_eq!(variable["reason"], "unavailable");
    }
}

#[test]
fn reproducibility_with_script_stubs() {
    // This fixture executes a script and also verifies that stubs are consumed
    // in declaration order.  Re-running uses fresh queues and compares JCS.
    let case = load(fixture_dir().join("decide/script-success.json"));
    let first = run_case(&case, false);
    let second = run_case(&case, false);
    assert_eq!(first, second, "script-backed fixture is not reproducible");
}

#[test]
fn reply_mismatch_variants() {
    let case = load(fixture_dir().join("decide/plugin-reply-mismatch.json"));
    let compiled = compile(&case["set"], &case["host"], &case["variables"]).expect("compile");
    let compiled = &compiled["compiled"];
    let paused = decide(compiled, &case["steps"][2]["args"], None).expect("decide");
    let request_id = paused["requests"][0]["requestId"]
        .as_str()
        .expect("requestId");
    let variants = vec![
        json!([]),
        json!([
            {"requestId":request_id,"status":"ok","result":{"score":85}},
            {"requestId":request_id,"status":"ok","result":{"score":85}}
        ]),
        json!([{"requestId":"unknown","status":"ok","result":{"score":85}}]),
        json!([
            {"requestId":request_id,"status":"ok","result":{"score":85}},
            {"requestId":"unknown","status":"ok","result":{"score":85}}
        ]),
    ];
    for replies in variants {
        let error = resume(compiled, &paused["state"], &replies, None).expect_err("reply mismatch");
        assert_eq!(error.kind, "engineInput");
        assert_eq!(error.code, "replyMismatch");
    }
}

#[test]
fn fixture_issue_code_table_is_complete() {
    let root = fixture_dir();
    let table = load(root.join("issue-codes.json"));
    let known = table
        .as_object()
        .expect("issue table")
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut paths = vec![
        root.join("host-validation.json"),
        root.join("variables.json"),
        root.join("dependencies.json"),
        root.join("pass-through-issues.json"),
    ];
    paths.extend(decide_fixture_paths());
    let mut triggered = BTreeSet::new();
    for path in paths {
        fn walk(
            value: &Value,
            known: &BTreeSet<String>,
            triggered: &mut BTreeSet<String>,
            context: &str,
        ) {
            match value {
                Value::Object(map) => {
                    if map.contains_key("code")
                        && map.contains_key("path")
                        && map.contains_key("params")
                    {
                        let code = map["code"].as_str().expect("issue code");
                        assert!(
                            known.contains(code),
                            "{context}: issue code {code} absent from issue-codes.json"
                        );
                        triggered.insert(code.to_owned());
                    }
                    for (key, child) in map {
                        walk(child, known, triggered, &format!("{context}/{key}"));
                    }
                }
                Value::Array(values) => {
                    for (index, child) in values.iter().enumerate() {
                        walk(child, known, triggered, &format!("{context}/{index}"));
                    }
                }
                _ => {}
            }
        }
        walk(
            &load(&path),
            &known,
            &mut triggered,
            path.to_string_lossy().as_ref(),
        );
    }
    let missing_triggers = known.difference(&triggered).cloned().collect::<Vec<_>>();
    assert!(
        missing_triggers.is_empty(),
        "issue codes without trigger fixtures: {missing_triggers:?}"
    );
    // Every decision-specific code has a positive compile-validation fixture.
    let covered = decide_fixture_paths()
        .into_iter()
        .flat_map(|path| {
            let case = load(path);
            case["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|step| step["op"] == "compile" && step["expect"]["status"] == "invalid")
                .flat_map(|step| {
                    step["expect"]["issues"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .cloned()
                })
                .filter_map(|issue| issue["code"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect::<BTreeSet<_>>();
    for code in [
        "duplicateStrategy",
        "modeMismatch",
        "emptyOutputs",
        "labelInvalid",
        "unknownDecisionLevel",
        "frequencyKeyField",
        "variableNotOnEvent",
    ] {
        assert!(
            covered.contains(code),
            "missing decision issue fixture {code}"
        );
    }
}

// Keep Map imported in this integration test: fixture comparisons intentionally
// operate on serde_json's insertion-preserving object representation.
const _: Option<Map<String, Value>> = None;

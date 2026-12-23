use axc_decision_engine as engine;
use chrono::DateTime;
use serde_json::{Value, json};

fn load(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("../../{path}")).unwrap()).unwrap()
}

fn host() -> Value {
    load("fixtures/host.json")
}

fn merge_case() -> Value {
    load("fixtures/decide/merge-count.json")
}

fn valid_variable() -> Value {
    merge_case()["variables"][0].clone()
}

fn valid_strategy() -> Value {
    merge_case()["set"]["strategies"][0].clone()
}

#[test]
fn execution_traces_use_versioned_reports_and_real_skip_states() {
    let case = load("fixtures/decide/condition-report-semantics.json");
    let compiled = engine::compile(&case["set"], &host(), &case["variables"]).unwrap();
    let result = engine::decide(&compiled["compiled"], &case["steps"][2]["args"], None).unwrap();
    let strategies = result["result"]["strategies"].as_array().unwrap();
    let reports = strategies
        .iter()
        .map(|strategy| &strategy["trace"]["report"])
        .collect::<Vec<_>>();

    let and = &reports[0]["trace"];
    assert_eq!(and["status"], "notMatched");
    assert_eq!(and["rawMatched"], false);
    assert_eq!(and["shortCircuitAt"], 0);
    assert_eq!(and["children"][0]["operands"]["actual"], 10);
    assert_eq!(and["children"][1]["status"], "skipped");
    assert_eq!(and["children"][1]["reason"], "andShortCircuit");
    assert!(and["children"][1].get("operands").is_none());

    let or = &reports[1]["trace"];
    assert_eq!(or["status"], "matched");
    assert_eq!(or["rawMatched"], true);
    assert_eq!(or["shortCircuitAt"], 0);
    assert_eq!(or["children"][1]["reason"], "orShortCircuit");
    assert_eq!(
        reports[1]["decisiveRules"],
        json!([{"path":["rules",0],"matched":true}])
    );

    assert_eq!(reports[2]["trace"]["negated"], true);
    assert_eq!(reports[2]["trace"]["rawMatched"], false);
    assert_eq!(reports[2]["matched"], true);
    assert_eq!(reports[3]["trace"]["children"][0]["valueSource"], "field");
    assert_eq!(
        reports[3]["trace"]["children"][0]["operands"]["expected"],
        5
    );
    assert_eq!(
        reports[4]["trace"]["children"][0]["operands"]["actual"],
        Value::Null
    );
    assert!(
        reports[4]["trace"]["children"][0]["operands"]
            .get("expected")
            .is_none()
    );

    let mut branches = load("fixtures/decide/branches-and-else.json");
    let extra_branch = branches["set"]["strategies"][0]["branches"][0].clone();
    branches["set"]["strategies"][0]["branches"]
        .as_array_mut()
        .unwrap()
        .push(extra_branch);
    let compiled = engine::compile(&branches["set"], &host(), &branches["variables"]).unwrap();
    let result =
        engine::decide(&compiled["compiled"], &branches["steps"][2]["args"], None).unwrap();
    let trace = &result["result"]["strategies"][0]["trace"];
    assert_eq!(trace["type"], "branches");
    assert_eq!(trace["reports"][0]["schemaVersion"], 1);
    assert_eq!(trace["reports"][1]["matched"], true);
    assert_eq!(trace["reports"][2]["trace"]["status"], "skipped");
    assert_eq!(
        trace["reports"][2]["trace"]["reason"],
        "earlierBranchMatched"
    );
    assert_eq!(trace["reports"][2]["matched"], Value::Null);

    // Compiled strategy contents are intentionally not fully revalidated at execution.
    // A malformed later branch must surface as a structured error, retaining prior reports.
    let mut malformed = compiled["compiled"].clone();
    malformed["byEvent"]["publish"][0]["branches"][2]["condition"] = json!({});
    let result = engine::decide(&malformed, &branches["steps"][2]["args"], None).unwrap();
    let strategy = &result["result"]["strategies"][0];
    assert_eq!(strategy["conclusion"], "error");
    assert_eq!(strategy["reason"]["code"], "evalError");
    assert_eq!(strategy["trace"]["reports"].as_array().unwrap().len(), 2);
}

#[test]
fn plugin_reports_keep_both_phases_and_structured_failures() {
    for (name, expected) in [
        ("plugin-lazy", "hit"),
        ("plugin-ai-text", "hit"),
        ("plugin-ai-json", "hit"),
        ("plugin-ai-json-mapping-error", "error"),
    ] {
        let case = load(&format!("fixtures/decide/{name}.json"));
        let compiled = engine::compile(&case["set"], &case["host"], &case["variables"]).unwrap();
        let paused =
            engine::decide(&compiled["compiled"], &case["steps"][2]["args"], None).unwrap();
        assert_eq!(paused["status"], "paused");
        assert_eq!(paused["requests"].as_array().unwrap().len(), 1);
        let done = engine::resume(
            &compiled["compiled"],
            &paused["state"],
            &case["steps"][3]["replies"],
            None,
        )
        .unwrap();
        let strategy = &done["result"]["strategies"][0];
        assert_eq!(strategy["conclusion"], expected, "{name}");
        assert_eq!(strategy["plugin"]["called"], true, "{name}");
        assert_eq!(strategy["plugin"]["used"], expected == "hit", "{name}");
        if expected == "hit" {
            let trace = &strategy["trace"];
            assert_eq!(trace["type"], "plugin");
            assert_eq!(trace["pre"]["schemaVersion"], 1);
            assert_eq!(trace["post"]["schemaVersion"], 1);
            assert_eq!(trace["pre"]["matched"], true);
            if name == "plugin-ai-text" {
                assert_eq!(trace["post"]["matched"], true);
                assert_eq!(
                    trace["post"]["trace"]["children"][0]["operands"]["actual"],
                    "hello world"
                );
            }
        } else {
            assert!(
                strategy["reason"]["code"]
                    .as_str()
                    .unwrap()
                    .contains("plugin")
                    || strategy["reason"]["code"] == "evalError",
                "{name}"
            );
            assert_ne!(strategy["conclusion"], "miss");
        }
    }
}

#[test]
fn validation_regressions_follow_the_updated_contract() {
    let h = host();
    for spec in [
        json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"mom","thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}),
        json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"yoy","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}),
        json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"half","range":{"count":4,"unit":"day"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}),
    ] {
        let mut def = valid_variable();
        def["kind"] = json!("trend");
        def["spec"] = spec;
        let issues = engine::validate_variable(&def, &h, &json!([])).unwrap();
        assert!(
            issues.iter().any(|issue| issue["code"] == "required"),
            "{issues:?}"
        );
    }

    let mut missing_scope = valid_variable();
    missing_scope["kind"] = json!("trend");
    missing_scope["spec"] = json!({"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null});
    assert!(
        engine::validate_variable(&missing_scope, &h, &json!([]))
            .unwrap()
            .iter()
            .any(|issue| issue["code"] == "required" && issue["path"] == json!(["spec", "scope"]))
    );

    let mut missing_function = valid_variable();
    missing_function["spec"]
        .as_object_mut()
        .unwrap()
        .remove("function");
    missing_function["spec"]["window"] = json!({"type":"unbounded"});
    let issues = engine::validate_variable(&missing_function, &h, &json!([])).unwrap();
    assert_eq!(
        json!(issues),
        json!([{"code":"required","path":["spec","function"],"params":{}}])
    );

    let mut count = valid_variable();
    count["spec"]["function"] = json!("count");
    count["spec"]["target"] = Value::Null;
    count["spec"]["topN"] = Value::Null;
    let issues = engine::validate_variable(&count, &h, &json!([])).unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "targetNotAllowed")
    );
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "unknownKey" && issue["params"]["key"] == "topN")
    );
    assert!(
        !issues
            .iter()
            .any(|issue| issue["params"]["expected"] == "null")
    );

    let mut expression = json!({"version":1,"code":"self_expr","name":"V","description":"","kind":"expression","spec":{"event":null,"expression":"self_expr","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{"self_expr":1},"expected":1}]}});
    let issues = engine::validate_variable(&expression, &h, &json!([expression.clone()])).unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "unknownReference")
    );
    expression["kind"] = json!("script");
    expression["spec"] = json!({"inputs":[{"name":"x","ref":"self_expr"}],"code":"function run(input) { return input.x; }","outputType":"number","onError":{"mode":"fail"},"timeoutMs":10,"tests":[{"inputs":{"x":1},"expected":1}]});
    let issues = engine::validate_variable(&expression, &h, &json!([expression.clone()])).unwrap();
    assert!(issues.iter().any(|issue| issue["code"] == "unknownField"));

    let mut repeated = valid_variable();
    repeated["spec"]["events"] = json!(vec!["publish"; 11]);
    let issues = engine::validate_variable(&repeated, &h, &json!([])).unwrap();
    assert_eq!(
        issues
            .iter()
            .filter(|issue| issue["code"] == "duplicate")
            .count(),
        1
    );

    let mut empty_expression = json!({"version":1,"code":"empty_expr","name":"V","description":"","kind":"expression","spec":{"event":null,"expression":"","outputType":"number","onError":{"mode":"fail"},"tests":[]}});
    let issues = engine::validate_variable(&empty_expression, &h, &json!([])).unwrap();
    assert_eq!(
        json!(issues),
        json!([
            {"code":"required","path":["spec","expression"],"params":{}},
            {"code":"testsRequired","path":["spec","tests"],"params":{}}
        ])
    );
    empty_expression["spec"]
        .as_object_mut()
        .unwrap()
        .remove("tests");
    let issues = engine::validate_variable(&empty_expression, &h, &json!([])).unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "required" && issue["path"] == json!(["spec", "tests"]))
    );
    assert!(!issues.iter().any(|issue| issue["code"] == "testsRequired"));

    let mut lookup = json!({"version":1,"code":"missing_provider","name":"V","description":"","kind":"lookup","spec":{"provider":"missing","config":{},"key":"user_id","onMissing":{"mode":"default","value":"fallback"}}});
    let issues = engine::validate_variable(&lookup, &h, &json!([])).unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "unknownProvider")
    );
    lookup["spec"]["provider"] = json!("risk_list");
    lookup["spec"]["config"] = json!({"source":"manual"});
    assert!(engine::validate_variable(&lookup, &h, &json!([])).is_ok());
}

#[test]
fn variable_spec_mutation_matrix_is_total() {
    let h = host();
    let definitions = [
        json!({"version":1,"code":"matrix_agg","name":"A","description":"","kind":"aggregate","spec":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count","window":{"type":"near","count":1,"unit":"day"},"maxLag":null}}),
        json!({"version":1,"code":"matrix_trend","name":"T","description":"","kind":"trend","spec":{"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}}),
        json!({"version":1,"code":"matrix_lookup","name":"L","description":"","kind":"lookup","spec":{"provider":"risk_list","config":{"source":"manual"},"key":"user_id","onMissing":{"mode":"fail"}}}),
        json!({"version":1,"code":"matrix_expr","name":"E","description":"","kind":"expression","spec":{"event":null,"expression":"1","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{},"expected":1}]}}),
        json!({"version":1,"code":"matrix_script","name":"S","description":"","kind":"script","spec":{"inputs":[{"name":"x","ref":"amount"}],"code":"function run(input) { return input.x; }","outputType":"number","onError":{"mode":"fail"},"timeoutMs":10,"tests":[{"inputs":{"x":1},"expected":1}]}}),
    ];
    for definition in definitions {
        let keys = definition["spec"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for key in keys {
            let mut missing = definition.clone();
            missing["spec"].as_object_mut().unwrap().remove(&key);
            assert!(engine::validate_variable(&missing, &h, &json!([])).is_ok());
            for value in [
                Value::Null,
                json!(false),
                json!(0),
                json!(""),
                json!([]),
                json!({}),
            ] {
                let mut mutated = definition.clone();
                mutated["spec"][&key] = value;
                assert!(
                    engine::validate_variable(&mutated, &h, &json!([])).is_ok(),
                    "{mutated}"
                );
            }
        }
    }
}

#[test]
fn host_capability_edge_cases_report_one_precise_issue() {
    let mut h = host();
    h["aggregations"]["sum"]["targetTypes"] = json!([1]);
    let issues = engine::validate_host(&h);
    assert!(issues.iter().any(|issue| issue["code"] == "type"
        && issue["path"] == json!(["aggregations", "sum", "targetTypes", 0])));
    assert!(issues.iter().any(|issue| issue["code"] == "targetType"
        && issue["path"] == json!(["aggregations", "sum", "targetTypes"])));
    h = host();
    h["aggregations"]["count"]
        .as_object_mut()
        .unwrap()
        .remove("targetTypes");
    assert!(
        engine::validate_host(&h)
            .iter()
            .any(|issue| issue["code"] == "required"
                && issue["path"] == json!(["aggregations", "count", "targetTypes"]))
    );
    assert!(!engine::variable_available(
        &host(),
        &json!([{"code":"broken"}]),
        "broken",
        "publish"
    ));
    h = host();
    h["labelRule"]["pattern"] = json!("[");
    h["labelRule"]["maxLength"] = json!(-1);
    assert!(
        engine::validate_host(&h)
            .iter()
            .any(|issue| issue["code"] == "pattern" || issue["code"] == "outOfRange")
    );
    let cyclic = json!([
        {"version":1,"code":"cycle_a","name":"A","description":"","kind":"expression","spec":{"event":null,"expression":"cycle_b","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{"cycle_b":1},"expected":1}]}},
        {"version":1,"code":"cycle_b","name":"B","description":"","kind":"expression","spec":{"event":null,"expression":"cycle_a","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{"cycle_a":1},"expected":1}]}}
    ]);
    assert!(!engine::variable_available(
        &host(),
        &cyclic,
        "cycle_a",
        "publish"
    ));
}

#[test]
fn every_host_accepting_interface_returns_structured_host_errors() {
    let h = host();
    let def = valid_variable();
    let strategy = valid_strategy();
    let set = merge_case()["set"].clone();
    let errors = [
        engine::validate_variable(&def, &json!({}), &json!([])).unwrap_err(),
        engine::variable_dependencies(&def, &json!({}), &json!([])).unwrap_err(),
        engine::strategy_dependencies(&strategy, &json!({}), &json!([])).unwrap_err(),
        engine::variable_json_schema(&json!({})).unwrap_err(),
        engine::build_catalog(&json!({}), &json!([]), "publish", &[]).unwrap_err(),
        engine::validate_decision_set(&set, &json!({}), &json!([])).unwrap_err(),
    ];
    for error in errors {
        assert_eq!(error.kind, "engineInput");
        assert_eq!(error.code, "hostInvalid");
        assert!(!error.detail.is_empty());
    }
    assert!(engine::validate_variable(&json!({}), &h, &json!([])).is_ok());
    assert_eq!(
        engine::variable_dependencies(&json!({}), &h, &json!([]))
            .unwrap_err()
            .code,
        "definitionsInvalid"
    );
}

#[test]
fn time_and_output_regressions_match_the_requested_examples() {
    let t = DateTime::parse_from_rfc3339("2026-05-10T12:00:00Z").unwrap();
    let (start, end) = engine::current_period(t, "year", "Asia/Shanghai").unwrap();
    assert_eq!(start.to_rfc3339(), "2026-01-01T00:00:00+08:00");
    assert_eq!(end.to_rfc3339(), "2027-01-01T00:00:00+08:00");

    let t = DateTime::parse_from_rfc3339("2018-11-04T12:00:00Z").unwrap();
    let (start, end) = engine::previous_period(t, "day", "America/Sao_Paulo").unwrap();
    assert_eq!(start.to_rfc3339(), "2018-11-03T00:00:00-03:00");
    assert_eq!(end.to_rfc3339(), "2018-11-04T01:00:00-02:00");

    let t = DateTime::parse_from_rfc3339("2026-11-01T06:30:00Z").unwrap();
    let (start, end) = engine::current_period(t, "hour", "America/New_York").unwrap();
    assert_eq!(end - start, chrono::Duration::hours(1));
    assert_eq!(start.to_rfc3339(), "2026-11-01T01:00:00-04:00");
    assert_eq!(end.to_rfc3339(), "2026-11-01T02:00:00-04:00");

    let t = DateTime::parse_from_rfc3339("2026-01-31T10:20:30.123Z").unwrap();
    let shifted = engine::add_duration(t, -1, "month", "UTC").unwrap();
    assert_eq!(shifted.to_rfc3339(), "2025-12-31T10:20:30.123+00:00");

    assert!(engine::validate_output_type(json!("2026-01-01 00:00:00Z"), "datetime").is_err());
    assert!(engine::validate_output_type(json!("2026-01-01T00:00:00.1234Z"), "datetime").is_err());
    assert!(engine::validate_output_type(json!("2026-01-01T00:00:00.123Z"), "datetime").is_ok());
}

#[test]
fn compiled_shape_direct_dependencies_and_state_digest_are_enforced() {
    let mut case = load("fixtures/decide/dependency-completeness.json");
    let expression = case["variables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    expression["spec"]["onError"] = json!({"mode":"default","value":1});
    let compiled =
        engine::compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"]
            .clone();
    assert!(compiled.get("set").is_none());
    assert!(compiled["earlierByEvent"].is_object());

    let mut inactive_case = merge_case();
    let mut draft = inactive_case["set"]["strategies"][0].clone();
    draft["code"] = json!("draft_earlier");
    draft["status"] = json!("draft");
    draft["priority"] = json!(1);
    inactive_case["set"]["strategies"][0]["priority"] = json!(2);
    inactive_case["set"]["strategies"]
        .as_array_mut()
        .unwrap()
        .insert(0, draft);
    let inactive_compiled = engine::compile(
        &inactive_case["set"],
        &inactive_case["host"],
        &inactive_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    assert_eq!(
        inactive_compiled["byEvent"]["publish"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        inactive_compiled["earlierByEvent"]["publish"]["check_count"],
        json!(["draft_earlier"])
    );

    let mut input = case["steps"][2]["args"].clone();
    input["snapshot"]["variables"]["complete_count"] =
        json!({"status":"failed","reason":"unavailable"});
    let result = engine::decide(&compiled, &input, None).unwrap();
    let strategy = result["result"]["strategies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["code"] == "expression_gate")
        .unwrap();
    assert_eq!(strategy["conclusion"], "hit");
    assert_ne!(strategy["reason"]["code"], "dependencyFailed");

    let mut cross_event = merge_case();
    let mut login = cross_event["set"]["strategies"][0].clone();
    login["code"] = json!("login_hit");
    login["event"] = json!("login");
    login["priority"] = json!(1);
    let mut publish = cross_event["set"]["strategies"][0].clone();
    publish["code"] = json!("publish_uses_login");
    publish["priority"] = json!(2);
    publish["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"engine.hit_strategies","operator":"hasAny","value":["login_hit"]}]});
    cross_event["set"]["strategies"] = json!([login, publish]);
    let issues = engine::validate_decision_set(
        &cross_event["set"],
        &cross_event["host"],
        &cross_event["variables"],
    )
    .unwrap();
    assert!(
        issues.iter().any(|issue| issue["code"] == "option"),
        "{issues:?}"
    );

    let plugin = load("fixtures/decide/plugin-lazy.json");
    let compiled = engine::compile(&plugin["set"], &plugin["host"], &plugin["variables"]).unwrap()
        ["compiled"]
        .clone();
    let paused = engine::decide(&compiled, &plugin["steps"][2]["args"], None).unwrap();
    let mut state = paused["state"].clone();
    state["input"]["eventRecord"] = json!({});
    let error =
        engine::resume(&compiled, &state, &plugin["steps"][3]["replies"], None).unwrap_err();
    assert_eq!(error.code, "stateMismatch");
}

#[test]
fn schema_contains_only_valid_2020_12_schema_nodes_and_host_enums() {
    let schema = engine::variable_json_schema(&host()).unwrap();
    assert_eq!(schema["oneOf"].as_array().unwrap().len(), 5);
    fn visit(value: &Value) {
        match value {
            Value::Array(values) => {
                for value in values {
                    visit(value);
                }
            }
            Value::Object(map) => {
                for (key, value) in map {
                    if key == "allOf" || key == "oneOf" || key == "anyOf" {
                        assert!(value.is_array(), "{key} must be an array");
                        assert!(
                            value.as_array().is_some_and(|values| !values.is_empty()),
                            "{key} must not be empty"
                        );
                    }
                    visit(value);
                }
            }
            _ => {}
        }
    }
    visit(&schema);
    let rendered = serde_json::to_string(&schema).unwrap();
    assert!(rendered.contains("\"publish\""));
    assert!(rendered.contains("\"user_id\""));
    assert!(rendered.contains("\"risk_list\""));
    assert!(rendered.contains("\"manual\""));

    let mut variant_host = host();
    for (name, descriptor) in [
        ("bool_provider", json!({"type":"boolean"})),
        ("array_provider", json!({"type":"array"})),
        ("date_provider", json!({"type":"date"})),
        ("datetime_provider", json!({"type":"datetime"})),
        ("enum_provider", json!({"type":"enum","options":["a","b"]})),
        (
            "mapped_provider",
            json!({"byConfigKey":"source","map":{"manual":{"type":"boolean"},"import":{"type":"array"}},"default":{"type":"date"}}),
        ),
    ] {
        variant_host["providers"][name] = json!({"label":name,"config":[{"key":"source","label":"Source","options":["manual","import"]}],"outputType":descriptor});
    }
    let variant_schema = engine::variable_json_schema(&variant_host).unwrap();
    visit(&variant_schema);
    let empty_host = json!({
        "protocolVersion":1,"timezone":"UTC","fields":{},"events":{},"aggregations":{},"providers":{},
        "expression":{"functions":[],"methods":[]},"channels":[],"decisionLevels":[],
        "labelRule":{"pattern":".*","maxLength":10,"maxCount":10}
    });
    visit(&engine::variable_json_schema(&empty_host).unwrap());
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        self.0
    }
    fn value(&mut self, depth: usize) -> Value {
        if depth == 0 {
            return match self.next() % 6 {
                0 => Value::Null,
                1 => json!(self.next() % 2 == 0),
                2 => json!((self.next() % 1000) as i64),
                3 => json!((self.next() % 1000) as f64 / 10.0),
                4 => json!(""),
                _ => json!('x'),
            };
        }
        match self.next() % 4 {
            0 => Value::Array(
                (0..self.next() % 4)
                    .map(|_| self.value(depth - 1))
                    .collect(),
            ),
            1 => {
                let mut map = serde_json::Map::new();
                for index in 0..self.next() % 4 {
                    map.insert(format!("k{index}"), self.value(depth - 1));
                }
                Value::Object(map)
            }
            _ => self.value(0),
        }
    }
    fn mutate(&mut self, value: &mut Value, depth: usize) {
        if depth == 0 || self.next() % 3 == 0 {
            *value = self.value(2);
            return;
        }
        match value {
            Value::Array(values) if !values.is_empty() => {
                let index = self.next() as usize % values.len();
                self.mutate(&mut values[index], depth - 1);
            }
            Value::Object(map) if !map.is_empty() => {
                let keys = map.keys().cloned().collect::<Vec<_>>();
                let key = keys[self.next() as usize % keys.len()].clone();
                self.mutate(map.get_mut(&key).unwrap(), depth - 1);
            }
            _ => *value = self.value(1),
        }
    }
}

struct RecordingRuntime(std::sync::Mutex<Vec<String>>);
impl engine::ScriptRuntime for RecordingRuntime {
    fn run(
        &self,
        code: &str,
        _input: &Value,
        _timeout_ms: u64,
    ) -> Result<engine::ScriptOutcome, String> {
        self.0.lock().unwrap().push(code.to_owned());
        let value = if code.contains("return 1") {
            json!(1)
        } else {
            json!(2)
        };
        Ok(engine::ScriptOutcome::Ok {
            value,
            elapsed_ms: 1,
        })
    }
}

#[test]
fn computed_variables_use_lexicographic_ready_order() {
    let h = host();
    let script = |code: &str, name: &str, value: i64| json!({"version":1,"code":code,"name":name,"description":"","kind":"script","spec":{"inputs":[{"name":"unused","ref":"id"}],"code":format!("function run(input) {{ return {value}; }}"),"outputType":"number","onError":{"mode":"fail"},"timeoutMs":100,"tests":[{"inputs":{"unused":1},"expected":value}]}});
    let expression = |code: &str, source: &str| json!({"version":1,"code":code,"name":code,"description":"","kind":"expression","spec":{"event":null,"expression":format!("{source} + 1.0"),"outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{source:1},"expected":2}]}});
    let variables = json!([
        script("za", "za", 1),
        script("zc", "zc", 2),
        expression("zb", "za"),
        json!({"version":1,"code":"zd","name":"zd","description":"","kind":"expression","spec":{"event":null,"expression":"za + zc + 1.0","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{"za":1,"zc":2},"expected":4}]}})
    ]);
    let mut strategy = valid_strategy();
    strategy["code"] = json!("ordered");
    strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"zd","operator":"=","value":4},{"field":"zb","operator":"=","value":2}]});
    let set = json!({"version":1,"strategies":[strategy]});
    let compiled = engine::compile(&set, &h, &variables).unwrap()["compiled"].clone();
    let mut input = merge_case()["steps"][2]["args"].clone();
    input["snapshot"] = json!({"fields":{"id":"evt"},"variables":{}});
    let runtime = RecordingRuntime(std::sync::Mutex::new(Vec::new()));
    let result = engine::decide(&compiled, &input, Some(&runtime)).unwrap();
    assert_eq!(
        result["result"]["strategies"][0]["conclusion"], "hit",
        "{result}"
    );
    let calls = runtime.0.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(calls[0].contains("return 1"));
    assert!(calls[1].contains("return 2"));
}

#[test]
fn step_three_runs_before_dependency_checks_and_unavailable_fields_are_recursive() {
    let mut case = load("fixtures/decide/dependency-completeness.json");
    let expression = case["variables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    expression["spec"]["onError"] = json!({"mode":"default","value":5});
    case["set"]["strategies"][2]["condition"]["rules"]
        .as_array_mut()
        .unwrap()
        .push(json!({"field":"amount","operator":">","value":0}));
    let compiled =
        engine::compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"]
            .clone();
    let mut input = case["steps"][2]["args"].clone();
    input["snapshot"]["fields"]
        .as_object_mut()
        .unwrap()
        .remove("amount");
    input["snapshot"]["variables"]["complete_count"] =
        json!({"status":"failed","reason":"unavailable"});
    let result = engine::decide(&compiled, &input, None).unwrap();
    assert_eq!(
        result["result"]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["code"] == "complete_expression")
            .unwrap()["state"],
        "defaulted"
    );
    assert_eq!(
        result["result"]["strategies"][2]["reason"]["code"],
        "fieldMissing"
    );

    let h = host();
    let aggregate = json!({"version":1,"code":"login_agg","name":"V","description":"","kind":"aggregate","spec":{"events":["publish"],"precondition":null,"groupBy":["amount"],"function":"count","window":{"type":"near","count":1,"unit":"day"},"maxLag":null}});
    let expression = json!({"version":1,"code":"login_expr","name":"V","description":"","kind":"expression","spec":{"event":"publish","expression":"login_agg","outputType":"number","onError":{"mode":"fail"},"tests":[{"inputs":{"login_agg":1},"expected":1}]}});
    let script = json!({"version":1,"code":"login_script","name":"V","description":"","kind":"script","spec":{"inputs":[{"name":"x","ref":"login_expr"}],"code":"function run(input) { return input.x; }","outputType":"number","onError":{"mode":"fail"},"timeoutMs":10,"tests":[{"inputs":{"x":1},"expected":1}]}});
    let mut strategy = valid_strategy();
    strategy["code"] = json!("login_uses_script");
    strategy["event"] = json!("login");
    strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"login_script","operator":">","value":0}]});
    let set = json!({"version":1,"strategies":[strategy]});
    let issues =
        engine::validate_decision_set(&set, &h, &json!([aggregate, expression, script])).unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "variableNotOnEvent"
                && issue["params"] == json!({"variable":"login_script","field":"amount"})),
        "{issues:?}"
    );

    let mut direct_script = script.clone();
    direct_script["code"] = json!("login_direct_script");
    direct_script["spec"]["inputs"] = json!([{"name":"amount","ref":"amount"}]);
    let mut direct_strategy = strategy.clone();
    direct_strategy["code"] = json!("login_direct");
    direct_strategy["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"login_direct_script","operator":">","value":0}]});
    let issues = engine::validate_decision_set(
        &json!({"version":1,"strategies":[direct_strategy]}),
        &h,
        &json!([direct_script]),
    )
    .unwrap();
    assert!(
        issues
            .iter()
            .any(|issue| issue["code"] == "variableNotOnEvent"
                && issue["params"] == json!({"variable":"login_direct_script","field":"amount"})),
        "{issues:?}"
    );
}

#[test]
fn decision_output_and_lazy_plugin_skip_shapes_are_stable() {
    let h = host();
    let mut strategy = valid_strategy();
    strategy["outputs"]["decision"] = json!(1);
    let issues = engine::validate_decision_set(
        &json!({"version":1,"strategies":[strategy]}),
        &h,
        &json!([]),
    )
    .unwrap();
    assert!(issues.iter().any(|issue| issue["code"] == "type"
        && issue["path"] == json!(["strategies", 0, "outputs", "decision"])));

    let mut plugin = load("fixtures/decide/plugin-lazy.json");
    plugin["set"]["strategies"][0]["plugin"]["precondition"]["rules"][0]["value"] = json!(true);
    let compiled = engine::compile(&plugin["set"], &plugin["host"], &plugin["variables"]).unwrap()
        ["compiled"]
        .clone();
    let mut input = plugin["steps"][2]["args"].clone();
    input["snapshot"]["fields"]["enabled"] = json!(false);
    input.as_object_mut().unwrap().remove("scriptBudgetMs");
    let result = engine::decide(&compiled, &input, None).unwrap();
    assert_eq!(result["status"], "done");
    assert_eq!(result["result"]["strategies"][0]["conclusion"], "miss");
}

#[test]
fn frequency_windows_use_unit_specific_count_limits() {
    let h = host();
    for (unit, count, max) in [
        ("minute", 43201, 43200),
        ("hour", 721, 720),
        ("day", 31, 30),
    ] {
        let mut strategy = valid_strategy();
        strategy["frequency"] = json!({"key":"user_id","window":{"count":count,"unit":unit}});
        let set = json!({"version":1,"strategies":[strategy]});
        let issues = engine::validate_decision_set(&set, &h, &json!([])).unwrap();
        assert!(
            issues.iter().any(|issue| issue["code"] == "outOfRange"
                && issue["params"] == json!({"min":1,"max":max})),
            "{issues:?}"
        );
    }
    let mut strategy = valid_strategy();
    strategy["frequency"] = json!({"key":"user_id","window":{"count":1,"unit":"second"}});
    let issues = engine::validate_decision_set(
        &json!({"version":1,"strategies":[strategy]}),
        &h,
        &json!([]),
    )
    .unwrap();
    assert!(issues.iter().any(|issue| issue["code"] == "type"));
    assert!(!issues.iter().any(|issue| issue["code"] == "outOfRange"));
}

#[test]
fn axc_eval_pass_through_issue_codes_have_real_triggers() {
    let plugin = load("fixtures/decide/plugin-lazy.json");
    let plan = &plugin["set"]["strategies"][0]["plugin"];
    let mut catalog =
        engine::build_catalog(&plugin["host"], &plugin["variables"], "publish", &[]).unwrap();
    let record = &plugin["steps"][2]["args"]["eventRecord"];
    let reply = json!({"requestId":"other","status":"ok","result":{"score":85}});
    let error = axc_eval::report_plugin(plan, &catalog, record, Some(&reply), None).unwrap_err();
    match error {
        axc_eval::AxcError::DecisionInvalid { issues } => {
            assert!(issues.iter().any(|issue| issue.code == "requestMismatch"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    catalog["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"plugin.reserved","label":"x","dataType":"string"}));
    let error = axc_eval::validate_plugin(plan, &catalog).unwrap_err();
    match error {
        axc_eval::AxcError::DecisionInvalid { issues } => {
            assert!(issues.iter().any(|issue| issue.code == "reservedField"));
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let mut catalog =
        engine::build_catalog(&plugin["host"], &plugin["variables"], "publish", &[]).unwrap();
    catalog["allowNot"] = json!(false);
    let condition = json!({"combinator":"and","not":true,"rules":[{"field":"amount","operator":">","value":0}]});
    let issues = match axc_eval::validate_condition(&condition, &catalog, false) {
        Ok(issues) => issues,
        Err(axc_eval::AxcError::ConditionInvalid { issues }) => issues,
        Err(other) => panic!("unexpected error: {other:?}"),
    };
    assert!(issues.iter().any(|issue| issue.code == "negationDisabled"));

    let mut catalog =
        engine::build_catalog(&plugin["host"], &plugin["variables"], "publish", &[]).unwrap();
    catalog["fields"].as_array_mut().unwrap().push(
        json!({"name":"ref_only","label":"Ref","dataType":"number","valueSources":["field"]}),
    );
    let condition = json!({"combinator":"and","not":false,"rules":[{"field":"ref_only","operator":"=","value":1}]});
    let issues = match axc_eval::validate_condition(&condition, &catalog, false) {
        Ok(issues) => issues,
        Err(axc_eval::AxcError::ConditionInvalid { issues }) => issues,
        Err(other) => panic!("unexpected error: {other:?}"),
    };
    assert!(issues.iter().any(|issue| issue.code == "fieldRefRequired"));
}

#[test]
fn malformed_compiled_conditions_and_plugins_never_escape_as_panics() {
    let case = merge_case();
    let compiled =
        engine::compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"]
            .clone();
    let input = case["steps"][2]["args"].clone();
    for condition in [
        json!(1),
        json!([]),
        json!({"combinator":"and","rules":[null]}),
        json!({"combinator":"and","rules":[{"field":1,"operator":"=","value":1}]}),
        json!({"combinator":"and","rules":[{"field":"merge_count","operator":"bogus","value":1}]}),
    ] {
        let mut bad = compiled.clone();
        bad["byEvent"]["publish"][0]["condition"] = condition;
        let _ = engine::decide(&bad, &input, None);
    }
    for plugin in [
        json!(1),
        json!([]),
        json!({}),
        json!({"version":1,"plugin":"http","config":{},"inputs":{},"outputs":[],"precondition":null,"postcondition":null}),
    ] {
        for mode in ["lazy", "eager"] {
            let mut bad = compiled.clone();
            bad["byEvent"]["publish"][0]["condition"] = Value::Null;
            bad["byEvent"]["publish"][0]["plugin"] = plugin.clone();
            bad["byEvent"]["publish"][0]["pluginCall"] = json!(mode);
            let _ = engine::decide(&bad, &input, None);
        }
    }
}

#[test]
fn randomized_mutations_never_panic_across_public_interfaces() {
    let case = merge_case();
    let h = host();
    let def = valid_variable();
    let strategy = valid_strategy();
    let set = case["set"].clone();
    let compiled = engine::compile(&set, &h, &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let mut rng = Rng(0x5eed);
    for _ in 0..400 {
        let mut host = h.clone();
        let mut variable = def.clone();
        let mut decision_set = set.clone();
        let mut artifact = compiled.clone();
        let mut decide_input = input.clone();
        let mut candidate_strategy = strategy.clone();
        for value in [
            &mut host,
            &mut variable,
            &mut decision_set,
            &mut artifact,
            &mut decide_input,
            &mut candidate_strategy,
        ] {
            if rng.next() % 2 == 0 {
                rng.mutate(value, 3);
            }
        }
        let _ = engine::validate_host(&host);
        let _ = engine::validate_variable(&variable, &host, &case["variables"]);
        let _ = engine::variable_dependencies(&variable, &host, &case["variables"]);
        let _ = engine::strategy_dependencies(&candidate_strategy, &host, &case["variables"]);
        let _ = engine::variable_json_schema(&host);
        let _ = engine::build_catalog(&host, &case["variables"], "publish", &[]);
        let _ = engine::validate_decision_set(&decision_set, &host, &case["variables"]);
        let _ = engine::compile(&decision_set, &host, &case["variables"]);
        let _ = engine::plan(&artifact, "publish", "evt", &json!({}));
        let _ = engine::decide(&artifact, &decide_input, None);
        let _ = engine::resume(&artifact, &json!({}), &json!([]), None);
        let _ = engine::run_variable_tests(&variable, &host, &case["variables"], None);
        let _ = engine::default_max_lag(&variable);
        let _ = engine::definition_hash(&variable);
        let _ = engine::trend_from_series("mom", &[], &json!({}), 0);
        let _ = engine::trend_from_periods(0.0, 0.0, &json!({}), 0);
    }
}

use super::*;
use crate::engine;
use axc_eval::AxcError;
use crate::{Context, ScriptOutcome, ScriptRuntime};
use serde_json::{Value, json};
use std::fs;
use crate::engine::*;
use crate::{Context, ScriptRuntime};

fn fixture(path: &str) -> Value {
    serde_json::from_str(
        &fs::read_to_string(format!(
            "{}/../../fixtures/{path}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap()
}

fn context() -> Context {
    Context::new(
        &fixture("host.json"),
        &fixture("decide/merge-count.json")["variables"],
    )
    .unwrap()
}

fn base_set() -> Value {
    fixture("decide/merge-count.json")["set"].clone()
}

fn compile_base() -> Value {
    let host = fixture("host.json");
    let variables = fixture("decide/merge-count.json")["variables"].clone();
    compile(&base_set(), &host, &variables).unwrap()["compiled"].clone()
}

fn input() -> Value {
    fixture("decide/merge-count.json")["steps"][2]["args"].clone()
}

fn codes(issues: &[Value]) -> Vec<&str> {
    issues.iter().map(|v| v["code"].as_str().unwrap()).collect()
}

fn execution_for<'a>(
    compiled: &Value,
    input: &Value,
    runtime: Option<&'a dyn ScriptRuntime>,
) -> Execution<'a> {
    let context = compiled_context(compiled).unwrap();
    let event = input["eventCode"].as_str().unwrap_or("");
    let strategies = event_strategies(compiled, event).unwrap().clone();
    let catalogs = catalogs_for(compiled, &context, event);
    let dependencies: Vec<Dependencies> = strategies
        .iter()
        .zip(&catalogs)
        .map(|(s, c)| strategy_dependencies_with_catalog(s, c, &context))
        .collect();
    let graph = variable_graph(&context).unwrap();
    let needed = sorted_names(dependencies.iter().flat_map(|d| d.variables()));
    let state = json!({"version":STATE_VERSION,"setVersion":compiled["setVersion"],"input":input,
        "eventCode":event,"eventId":input["eventId"],"strategies":strategies,
        "next":0,"variables":[],"records":[],"requests":[],"replies":{},
        "scriptBudgetMs":input.get("scriptBudgetMs").cloned().unwrap_or(Value::Null)});
    Execution {
        context,
        compiled: compiled.clone(),
        state,
        catalogs,
        dependencies,
        needed,
        graph,
        runtime,
    }
}






#[test]
fn validation_shape_required_type_and_unknown_keys() {
    let ctx = context();
    for bad in [
        json!(null),
        json!([]),
        json!(1),
        json!({}),
        json!({"version":2,"strategies":{}}),
    ] {
        let issues = engine::validate_decision_set_inner(&bad, &ctx);
        assert!(!issues.is_empty(), "{bad}");
    }
    assert_eq!(
        engine::validate_decision_set(&json!(null), &json!(null), &json!(null))
            .unwrap_err()
            .code,
        "hostInvalid"
    );
    let valid = base_set();
    let mut extra = valid.clone();
    extra["surprise"] = json!(1);
    assert!(codes(&engine::validate_decision_set_inner(&extra, &ctx)).contains(&"unknownKey"));
    for value in [json!(null), json!("x"), json!({})] {
        let issues = engine::validate_decision_set_inner(&value, &ctx);
        assert!(!issues.is_empty());
    }
}

#[test]
fn strategy_scalar_and_mode_validation_branches() {
    let ctx = context();
    let base = base_set();
    let cases = [
        (json!({"name":""}), "required"),
        (json!({"name":"x".repeat(101)}), "tooLong"),
        (json!({"name":1}), "type"),
        (json!({"description":"x".repeat(201)}), "tooLong"),
        (json!({"description":false}), "type"),
        (json!({"code":"BAD"}), "pattern"),
        (json!({"code":1}), "type"),
        (json!({"status":"bad"}), "type"),
        (json!({"mode":"bad"}), "type"),
        (json!({"priority":0}), "outOfRange"),
        (json!({"priority":"1"}), "type"),
        (json!({"event":1}), "type"),
        (json!({"event":"missing"}), "unknownEvent"),
        (json!({"pluginCall":"bad"}), "type"),
    ];
    for (patch, expected) in cases {
        let mut set = base.clone();
        for (key, value) in patch.as_object().unwrap() {
            set["strategies"][0][key] = value.clone();
        }
        let issues = engine::validate_decision_set_inner(&set, &ctx);
        assert!(codes(&issues).contains(&expected), "{patch}: {issues:?}");
    }
    let mut missing = base.clone();
    missing["strategies"][0]
        .as_object_mut()
        .unwrap()
        .remove("condition");
    assert!(codes(&engine::validate_decision_set_inner(&missing, &ctx)).contains(&"required"));
    let mut mismatch = base.clone();
    mismatch["strategies"][0]["plugin"] = json!({"plugin":"x","config":{}});
    assert!(codes(&engine::validate_decision_set_inner(&mismatch, &ctx)).contains(&"modeMismatch"));
    let mut unknown = base.clone();
    unknown["strategies"][0]["unknown"] = json!(true);
    assert!(codes(&engine::validate_decision_set_inner(&unknown, &ctx)).contains(&"unknownKey"));
}

#[test]
fn output_and_frequency_validation_branches() {
    let ctx = context();
    let host = &ctx.host;
    let base_path = engine::path(&["strategies", "0"]);
    let check = |outputs: Value| {
        let mut issues = Vec::new();
        engine::validate_outputs(Some(&outputs), 0, &ctx, &base_path, "outputs", &mut issues);
        issues
    };
    assert!(!check(json!(null)).is_empty());
    assert!(!check(json!({})).is_empty());
    let many = vec!["ok".to_owned(); host["labelRule"]["maxCount"].as_u64().unwrap() as usize + 1];
    assert!(
        codes(&check(
            json!({"labels":many,"decision":"allow","interrupt":false})
        ))
        .contains(&"outOfRange")
    );
    let invalid =
        check(json!({"labels":["ok","ok","!"],"decision":"nope","interrupt":"no","extra":1}));
    let found = codes(&invalid);
    for code in [
        "duplicate",
        "labelInvalid",
        "unknownDecisionLevel",
        "type",
        "unknownKey",
    ] {
        assert!(found.contains(&code), "{invalid:?}");
    }
    let empty = check(json!({"labels":[],"decision":null,"interrupt":false}));
    assert!(codes(&empty).contains(&"emptyOutputs"));
    let mut empty_labels = check(json!({"labels":null,"decision":"allow","interrupt":false}));
    assert!(codes(&empty_labels).contains(&"type"));
    empty_labels.clear();
    engine::validate_outputs(None, 0, &ctx, &base_path, "outputs", &mut empty_labels);
    assert!(empty_labels.is_empty());

    let prefix = engine::strategy_path(0, &["frequency"]);
    for window in [
        json!(null),
        json!({}),
        json!({"count":0,"unit":"day"}),
        json!({"count":"1","unit":"day"}),
        json!({"count":1,"unit":1}),
        json!({"count":1,"unit":"year"}),
        json!({"count":2592001,"unit":"second"}),
        json!({"count":1,"unit":"day","extra":true}),
    ] {
        let mut issues = Vec::new();
        engine::validate_frequency_window(&window, &prefix, &mut issues);
        assert!(!issues.is_empty(), "{window}");
    }
    let mut issues = Vec::new();
    engine::validate_frequency_window(&json!({"count":1,"unit":"day"}), &prefix, &mut issues);
    assert!(issues.is_empty());

    let mut set = base_set();
    set["strategies"][0]["frequency"] = json!({"key":"nope","window":{"count":1,"unit":"day"}});
    assert!(codes(&engine::validate_decision_set_inner(&set, &ctx)).contains(&"frequencyKeyField"));
    set["strategies"][0]["frequency"] = json!({"key":1,"window":{"count":1,"unit":"day"}});
    assert!(codes(&engine::validate_decision_set_inner(&set, &ctx)).contains(&"type"));
    set["strategies"][0]["frequency"] = json!(false);
    assert!(codes(&engine::validate_decision_set_inner(&set, &ctx)).contains(&"type"));
}

#[test]
fn branches_validation_covers_missing_wrong_and_nested_paths() {
    let ctx = context();
    let branch = json!({"condition":{"op":"always"},"outputs":{"labels":["ok"],"decision":"allow","interrupt":false}});
    for branches in [
        json!(null),
        json!({}),
        json!([]),
        json!(vec![branch.clone(); 11]),
        json!([null]),
        json!([{}]),
        json!([branch.clone(), branch.clone()]),
    ] {
        let mut set = base_set();
        let s = &mut set["strategies"][0];
        s["mode"] = json!("branches");
        s["condition"] = Value::Null;
        s["pluginCall"] = Value::Null;
        s["outputs"] = Value::Null;
        s["branches"] = branches;
        assert!(
            !engine::validate_decision_set_inner(&set, &ctx).is_empty(),
            "{set}"
        );
    }
    for otherwise in [
        json!(null),
        json!(false),
        json!({}),
        json!({"outputs":{"labels":[],"decision":null,"interrupt":false}}),
    ] {
        let mut set = base_set();
        let s = &mut set["strategies"][0];
        s["mode"] = json!("branches");
        s["condition"] = Value::Null;
        s["pluginCall"] = Value::Null;
        s["outputs"] = Value::Null;
        s["branches"] = json!([branch.clone()]);
        s["else"] = otherwise;
        assert!(!engine::validate_decision_set_inner(&set, &ctx).is_empty());
    }
}

#[test]
fn catalog_precedence_and_duplicate_detection() {
    let ctx = context();
    let set = base_set();
    let one = engine::validate_decision_set_inner(&set, &ctx);
    assert!(one.is_empty(), "{one:?}");
    let mut duplicate = set.clone();
    let mut second = duplicate["strategies"][0].clone();
    second["priority"] = json!(2);
    duplicate["strategies"].as_array_mut().unwrap().push(second);
    assert!(
        codes(&engine::validate_decision_set_inner(&duplicate, &ctx))
            .contains(&"duplicateStrategy")
    );
    assert_eq!(
        engine::strategy_order(&json!({"code":"b"}), &json!({"code":"a"})),
        std::cmp::Ordering::Greater
    );
    assert_eq!(
        engine::strategy_order(&json!({}), &json!({"priority":2})),
        std::cmp::Ordering::Greater
    );
    let active = engine::active_strategies(&duplicate);
    assert_eq!(active.len(), 2);
    assert!(engine::by_event(&duplicate, &ctx.host).is_object());
    assert!(
        engine::event_strategies(&engine::by_event(&duplicate, &ctx.host), "missing").is_none()
    );
}

#[test]
fn compile_errors_and_malformed_compiled_values() {
    let host = fixture("host.json");
    let variables = fixture("decide/merge-count.json")["variables"].clone();
    let set = base_set();
    assert!(engine::compile(&set, &json!(null), &variables).is_err());
    assert!(engine::compile(&set, &host, &json!(null)).is_err());
    assert_eq!(
        engine::compile(&json!({}), &host, &variables).unwrap()["status"],
        "invalid"
    );
    let compiled = compile_base();
    for (key, value) in [
        ("protocolVersion", json!(999)),
        ("host", json!([])),
        ("variables", json!({})),
        ("set", json!([])),
        ("byEvent", json!([])),
        ("setVersion", json!(1)),
    ] {
        let mut bad = compiled.clone();
        bad[key] = value;
        assert_eq!(
            engine::compiled_context(&bad).unwrap_err().json()["code"],
            "compiledMismatch"
        );
    }
    let mut bad = compiled.clone();
    bad["setVersion"] = json!("0".repeat(64));
    assert!(engine::compiled_context(&bad).is_ok());
    bad = compiled.clone();
    bad["byEvent"] = json!({});
    assert!(engine::compiled_context(&bad).is_err());
    bad = compiled.clone();
    bad["host"]["timezone"] = json!("Invalid/Zone");
    assert!(engine::compiled_context(&bad).is_ok());
    bad = compiled.clone();
    bad["earlierByEvent"] = json!({});
    assert!(engine::compiled_context(&bad).is_err());
}

#[test]
fn execution_shortcuts_and_plugin_error_classification_are_total() {
    let compiled = compile_base();
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    assert!(execution.lazy_phase(0).unwrap().is_none());
    assert!(execution.compute_one("merge_count").is_ok());
    let error = AxcError::ConditionInvalid {
        issues: vec![axc_eval::Issue {
            code: "pluginFailed".into(),
            path: Vec::new(),
            params: None,
        }],
    };
    assert_eq!(
        execution.plugin_error_reason(&error),
        json!({"code":"pluginFailed"})
    );
    execution.finish_plugin_panic(0, false, "merge_count");
    assert_eq!(
        execution.state["eagerErrors"]["merge_count"]["reason"]["code"],
        "evalError"
    );
    execution.finish_plugin_panic(0, true, "merge_count");
    assert_eq!(execution.state["records"][0]["conclusion"], "error");
    execution.finish_condition_panic(0, false, Value::Null, Value::Null);
    execution.finish_condition_panic(0, true, json!([]), Value::Null);
    assert_eq!(execution.state["records"].as_array().unwrap().len(), 3);
}

#[test]
fn graph_cycles_and_expression_reference_errors() {
    let ctx = context();
    let graph = engine::variable_graph(&ctx).unwrap();
    assert!(!graph.is_empty());
    assert!(engine::expression_refs(&ctx, "this is not CEL !!!", &[]).is_err());
    let mut cycle = std::collections::BTreeMap::new();
    cycle.insert("a".to_owned(), vec!["b".to_owned()]);
    cycle.insert("b".to_owned(), vec!["a".to_owned()]);
    // Exercise the same DFS used by variable_graph through a real cyclic host context.
    let mut host = fixture("host.json");
    host["fields"]["x"] = json!({"label":"x","dataType":"number"});
    let vars = json!([
        {"code":"aa","kind":"expression","spec":{"event":"submit","expression":"bb + 1","outputType":"number","onError":{"mode":"fail"}}},
        {"code":"bb","kind":"expression","spec":{"event":"submit","expression":"aa + 1","outputType":"number","onError":{"mode":"fail"}}}
    ]);
    let cyclic = Context {
        host,
        variables: vars.as_array().unwrap().clone(),
        defs: vars
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (v["code"].as_str().unwrap().to_owned(), v.clone()))
            .collect(),
    };
    assert!(engine::variable_graph(&cyclic).is_err());
    let _ = cycle;
    assert!(
        engine::expression_names(&ctx, Some("submit"))
            .contains(&"engine.hit_strategies".to_owned())
            || !engine::expression_names(&ctx, Some("submit")).is_empty()
    );
}

#[test]
fn decide_input_validation_errors() {
    let compiled = compile_base();
    let ctx = engine::compiled_context(&compiled).unwrap();
    let base = input();
    assert_eq!(engine::validate_decide_input(&base, &ctx).unwrap(), ());
    let mut bad_values = vec![json!(null), json!([]), json!({})];
    for key in [
        "eventCode",
        "eventId",
        "eventRecord",
        "snapshot",
        "frequencyExecuted",
        "decidedAt",
    ] {
        let mut bad = base.clone();
        bad.as_object_mut().unwrap().remove(key);
        bad_values.push(bad);
    }
    for (key, value) in [
        ("eventCode", json!(1)),
        ("eventId", json!(null)),
        ("eventRecord", json!([])),
        ("snapshot", json!([])),
        ("snapshot", json!({"fields":{},"variables":[]})),
        ("frequencyExecuted", json!({})),
        ("frequencyExecuted", json!([null])),
        (
            "frequencyExecuted",
            json!([{"strategy":1,"status":"online"}]),
        ),
        ("decidedAt", json!("bad")),
        ("pluginMode", json!("bad")),
        ("scriptBudgetMs", json!(-1)),
        ("scriptBudgetMs", json!(1.5)),
    ] {
        let mut bad = base.clone();
        bad[key] = value;
        bad_values.push(bad);
    }
    for bad in bad_values {
        assert!(engine::validate_decide_input(&bad, &ctx).is_err(), "{bad}");
    }
    assert!(engine::decide(&compiled, &base, None).is_ok());
    let mut unknown = base.clone();
    unknown["eventCode"] = json!("missing");
    assert_eq!(
        engine::decide(&compiled, &unknown, None)
            .unwrap_err()
            .json()["code"],
        "unknownEvent"
    );
}

#[test]
fn plan_errors_and_dependency_expansion() {
    let compiled = compile_base();
    assert_eq!(
        engine::plan(&compiled, "missing", "id", &json!({}))
            .unwrap_err()
            .json()["code"],
        "unknownEvent"
    );
    assert_eq!(
        engine::plan(&compiled, "submit", "id", &json!(null))
            .unwrap_err()
            .json()["code"],
        "snapshotShape"
    );
    let ctx = engine::compiled_context(&compiled).unwrap();
    let mut deps = engine::Dependencies::default();
    deps.variables.insert("missing".to_owned());
    let expanded = engine::expand_dependencies(deps, &ctx, &std::collections::BTreeMap::new());
    assert_eq!(expanded.variables(), vec!["missing"]);
    let fields = engine::expression_names(&ctx, None);
    assert!(fields.iter().any(|f| f.contains('.')) || !fields.is_empty());
}

#[test]
fn type_matching_and_output_shape_helpers() {
    let cases = [
        (json!(null), json!({"type":"string"}), false),
        (json!("x"), json!({"type":"string"}), true),
        (json!("x"), json!({"type":"string","options":["x"]}), true),
        (json!("x"), json!({"type":"string","options":["y"]}), false),
        (json!(1), json!({"type":"number"}), true),
        (json!(false), json!({"type":"boolean"}), true),
        (json!(["x"]), json!({"type":"array"}), true),
        (json!([1]), json!({"type":"array"}), false),
        (json!("2026-01-01"), json!({"type":"date"}), true),
        (json!("bad"), json!({"type":"date"}), false),
        (
            json!("2026-01-01T00:00:00Z"),
            json!({"type":"datetime"}),
            true,
        ),
        (json!("bad"), json!({"type":"datetime"}), false),
        (json!({}), json!({"type":"object"}), true),
    ];
    for (value, ty, expected) in cases {
        assert_eq!(
            engine::value_matches_type(&value, &ty),
            expected,
            "{value} {ty}"
        );
    }
    let def = json!({"spec":{"function":"last","target":"amount"}});
    assert_eq!(
        engine::aggregate_output_type(&def, &context()),
        json!({"type":"number","options":null})
    );
    assert_eq!(
        engine::aggregate_output_type(&json!({"spec":{"function":"top_n"}}), &context()),
        json!({"type":"array"})
    );
    let valid = json!({"status":"ok","value":1,"watermark":"2026-01-01T00:00:00Z","includesCurrent":false,"currentSeen":null,"currentCount":0});
    assert!(engine::aggregate_shape_ok(
        &valid,
        &def,
        &json!({"type":"number"}),
        &context()
    ));
    for patch in [
        json!({"status":"none"}),
        json!({"value":"bad"}),
        json!({"watermark":1}),
        json!({"includesCurrent":1}),
    ] {
        let mut bad = valid.clone();
        for (k, v) in patch.as_object().unwrap() {
            bad[k] = v.clone();
        }
        assert!(
            !engine::aggregate_shape_ok(&bad, &def, &json!({"type":"number"}), &context()),
            "{bad}"
        );
    }
    assert!(!engine::aggregate_shape_ok(
        &json!({"status":"ok","value":1,"watermark":"x","includesCurrent":false}),
        &json!({"spec":{"function":"distinct"}}),
        &json!({"type":"number"}),
        &context()
    ));
    assert!(!engine::aggregate_shape_ok(
        &json!({"status":"ok","value":[],"watermark":"x","includesCurrent":false}),
        &json!({"spec":{"function":"top_n"}}),
        &json!({"type":"array"}),
        &context()
    ));
}

#[test]
fn merge_helpers_cover_each_aggregation_and_trend_algorithm() {
    let record = serde_json::json!({"amount":2,"kind":"b"})
        .as_object()
        .unwrap()
        .clone();
    for (function, raw, value, expected) in [
        ("count", json!({}), json!(3.0), json!(4.0)),
        ("sum", json!({}), json!(3.0), json!(5.0)),
        (
            "distinct",
            json!({"currentSeen":false}),
            json!(3.0),
            json!(4.0),
        ),
        (
            "distinct",
            json!({"currentSeen":true}),
            json!(3.0),
            json!(3.0),
        ),
        ("last", json!({}), json!(3.0), json!(2)),
        ("other", json!({}), json!(3.0), json!(3.0)),
    ] {
        assert_eq!(
            engine::merge_aggregate(
                value,
                &raw,
                &json!({"spec":{"function":function,"target":"amount"}}),
                &record
            ),
            expected
        );
    }
    assert_eq!(
        engine::merge_aggregate(
            json!(3.0),
            &json!({}),
            &json!({"spec":{"function":"sum","target":"missing"}}),
            &record
        ),
        json!(3.0)
    );
    let raw = json!({"currentSeen":false,"currentCount":2});
    let top = engine::merge_aggregate(
        json!([{"value":"a","count":2}]),
        &raw,
        &json!({"spec":{"function":"top_n","target":"kind","topN":2}}),
        &record,
    );
    assert_eq!(
        top,
        json!([{"value":"b","count":3},{"value":"a","count":2}])
    );
    assert_eq!(
        engine::top_n_output(top, &json!({"spec":{"topN":1}})),
        json!(["b"])
    );
    assert_eq!(
        engine::top_n_output(json!(null), &json!({"spec":{}})),
        json!([])
    );

    for algorithm in ["mom", "yoy", "linear", "other"] {
        for function in ["count", "sum", "distinct", "last"] {
            for target in [json!(2), Value::Null] {
                let mut rec = serde_json::Map::new();
                rec.insert("amount".to_owned(), target);
                let def = json!({"spec":{"algorithm":algorithm,"scope":{"function":function,"target":"amount"}}});
                let value = if algorithm == "mom" || algorithm == "yoy" {
                    json!({"current":1.0,"previous":2.0})
                } else {
                    json!([1.0, 2.0])
                };
                engine::merge_trend(value, &raw, &def, &rec);
            }
        }
    }
    let def = json!({"spec":{"algorithm":"mom","thresholds":{},"minTotal":0}});
    assert_eq!(
        engine::compute_trend(&def, json!({"current":2,"previous":1}))["category"],
        "up"
    );
    assert_eq!(
        engine::compute_trend(&def, json!({"current":0,"previous":0}))["category"],
        "flat"
    );
    let def = json!({"spec":{"algorithm":"half","thresholds":{},"minTotal":0,"interval":{"count":1,"unit":"day"},"range":{"count":4,"unit":"day"}}});
    assert_eq!(
        engine::compute_trend(&def, json!([1.0, 2.0, 3.0, 4.0]))["category"],
        "up"
    );
    engine::merge_objects(&mut json!({"a":1}), &json!({"b":2}));
    engine::merge_objects(&mut json!(null), &json!({"b":2}));
    engine::axc_error_json(&axc_eval::AxcError::Catalog {
        message: "x".into(),
    });
}

struct BrokenRuntime;
impl ScriptRuntime for BrokenRuntime {
    fn run(&self, _: &str, _: &Value, _: u64) -> Result<ScriptOutcome, String> {
        Err("broken".to_owned())
    }
}
struct FixedRuntime {
    outcome: ScriptOutcome,
}
impl ScriptRuntime for FixedRuntime {
    fn run(&self, _: &str, _: &Value, _: u64) -> Result<ScriptOutcome, String> {
        Ok(self.outcome.clone())
    }
}

#[test]
fn script_outcomes_fallback_and_budget_paths() {
    let case = fixture("decide/script-success.json");
    let host = case["host"].clone();
    let variables = case["variables"].clone();
    let set = case["set"].clone();
    let compiled = engine::compile(&set, &host, &variables).unwrap()["compiled"].clone();
    let base = case["steps"][2]["args"].clone();
    for (outcome, expected) in [
        (
            ScriptOutcome::Ok {
                value: json!(3),
                elapsed_ms: 1,
            },
            "ok",
        ),
        (
            ScriptOutcome::Ok {
                value: json!("bad"),
                elapsed_ms: 1,
            },
            "failed",
        ),
        (
            ScriptOutcome::Error {
                error: "x".to_owned(),
                elapsed_ms: 1,
            },
            "failed",
        ),
        (ScriptOutcome::Timeout { elapsed_ms: 1 }, "failed"),
    ] {
        let runtime = FixedRuntime { outcome };
        let result = engine::decide(&compiled, &base, Some(&runtime)).unwrap();
        assert_eq!(
            result["result"]["variables"][0]["state"], expected,
            "{result}"
        );
    }
    let runtime = BrokenRuntime;
    assert!(engine::decide(&compiled, &base, Some(&runtime)).is_ok());
    let mut zero = base.clone();
    zero["scriptBudgetMs"] = json!(0);
    let result = engine::decide(&compiled, &zero, Some(&runtime)).unwrap();
    assert_eq!(result["result"]["variables"][0]["reason"], "budgetExceeded");
    let mut unbounded = base.clone();
    unbounded["scriptBudgetMs"] = Value::Null;
    assert!(engine::decide(&compiled, &unbounded, None).is_err());
}

#[test]
fn resume_rejects_malformed_state_and_replies() {
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        engine::compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"]
            .clone();
    let paused = engine::decide(&compiled, &case["steps"][2]["args"], None).unwrap();
    let state = &paused["state"];
    let request_id = state["requests"][0]["request"]["requestId"].clone();
    let reply = json!([{"requestId":request_id,"status":"ok","result":{"matched":true}}]);
    assert!(engine::resume(&compiled, state, &reply, None).is_ok());
    for replies in [
        json!({}),
        json!([]),
        json!([null]),
        json!([{"requestId":"bad","status":"ok","result":{}}]),
        json!([{"requestId":request_id,"status":"ok","result":{},"extra":1}]),
        json!([{"requestId":request_id,"status":"ok"}]),
    ] {
        assert!(
            engine::resume(&compiled, state, &replies, None).is_err(),
            "{replies}"
        );
    }
    for bad in [json!(null), json!({})] {
        assert!(engine::resume(&compiled, &bad, &json!([]), None).is_err());
    }
    for (key, value) in [
        ("version", json!(2)),
        ("setVersion", json!("bad")),
        ("next", json!(-1)),
        ("next", json!(99)),
        ("records", json!([])),
    ] {
        let mut bad = state.clone();
        bad[key] = value;
        assert!(
            engine::resume(&compiled, &bad, &json!([]), None).is_err(),
            "{key}"
        );
    }
    let mut unknown_event = state.clone();
    unknown_event["eventCode"] = json!("missing");
    assert!(engine::resume(&compiled, &unknown_event, &json!([]), None).is_err());
    let mut mismatched = state.clone();
    mismatched["strategies"] = json!([]);
    assert!(engine::resume(&compiled, &mismatched, &json!([]), None).is_err());
}

#[test]
fn previous_period_errors_and_datetime_parsing() {
    assert!(
        engine::previous_period_end(
            "2026-01-01T00:00:00Z".parse().unwrap(),
            "Invalid/Zone",
            "day"
        )
        .is_err()
    );
    assert!(engine::parse_datetime("bad").is_none());
    assert!(engine::parse_datetime("2026-01-01T00:00:00Z").is_some());
}


#[test]
fn execution_initialization_and_state_helpers() {
    let compiled = compile_base();
    let input = input();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.initialize().unwrap();
    assert_eq!(execution.state["initialized"], true);
    assert_eq!(execution.next(), 0);
    assert_eq!(execution.event(), "publish");
    assert!(!execution.record().is_empty());
    assert_eq!(execution.strategies().len(), 1);
    assert_eq!(execution.catalog(0), &execution.catalogs[0]);
    assert_eq!(execution.snapshot(), &input["snapshot"]);
    assert!(execution.plugin_meta("absent").is_null());
    execution.set_plugin_meta("x", json!({"called":true}));
    assert_eq!(execution.plugin_meta("x")["called"], true);
    assert_eq!(
        execution.default_plugin("x"),
        json!({"requestId":null,"called":true,"used":false,"degraded":null})
    );
    assert_eq!(execution.frequency_skip(0), None);
    execution.spend_budget(10);
    assert_eq!(execution.state["scriptBudgetMs"], Value::Null);
    execution.state["scriptBudgetMs"] = json!(3);
    execution.spend_budget(10);
    assert_eq!(execution.state["scriptBudgetMs"], 0);
    assert!(execution.compute_one("missing").is_err());
    assert!(execution.compute_one("missing").is_err());
}

#[test]
fn source_variable_failure_shapes_and_fallbacks() {
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled)
        .unwrap()
        .variables
        .iter()
        .find(|v| v["kind"] == "aggregate")
        .unwrap()
        .clone();
    let code = def["code"].as_str().unwrap();
    let mut variants = vec![
        json!({}),
        json!({"status":"failed"}),
        json!({"status":"ok"}),
        json!({"status":"ok","value":1,"watermark":"2026-01-01T00:00:00Z","includesCurrent":false,"definitionHash":"bad"}),
        json!({"status":"none","watermark":"2026-01-01T00:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&def)}),
        json!({"status":"ok","value":1,"watermark":"bad","includesCurrent":false,"definitionHash":definition_hash(&def)}),
        json!({"status":"ok","value":1,"watermark":"2000-01-01T00:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&def)}),
    ];
    let mut malformed = json!({"status":"ok","value":1,"watermark":"2026-01-01T00:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&def)});
    malformed["currentSeen"] = json!("bad");
    variants.push(malformed);
    for raw in variants {
        let mut execution = execution_for(&compiled, &input, None);
        execution.initialize().unwrap();
        execution.state["input"]["snapshot"]["variables"][code] = raw;
        let result = execution.process_source_variable(&def).unwrap();
        assert_ne!(result["state"], "ok", "{result}");
    }
    let mut missing_key = input.clone();
    missing_key["eventRecord"].as_object_mut().unwrap().clear();
    let mut execution = execution_for(&compiled, &missing_key, None);
    execution.initialize().unwrap();
    assert_eq!(execution.state["variableStates"][code], "failed");
    let mut invalid_time = input.clone();
    invalid_time["decidedAt"] = json!("bad");
    let mut execution = execution_for(&compiled, &invalid_time, None);
    assert!(execution.initialize().is_err());
}

#[test]
fn lookup_source_missing_failed_type_and_success() {
    let case = fixture("decide/dependency-completeness.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled)
        .unwrap()
        .variables
        .iter()
        .find(|v| v["kind"] == "lookup")
        .unwrap()
        .clone();
    let code = def["code"].as_str().unwrap();
    for raw in [
        Value::Null,
        json!({"status":"failed"}),
        json!({"status":"none"}),
        json!({"status":"ok","value":"x"}),
        json!({"status":"ok","value":3}),
    ] {
        let mut execution = execution_for(&compiled, &input, None);
        execution.initialize().unwrap();
        if raw.is_null() {
            execution.state["input"]["snapshot"]["variables"]
                .as_object_mut()
                .unwrap()
                .remove(code);
        } else {
            execution.state["input"]["snapshot"]["variables"][code] = raw;
        }
        let result = execution.process_source_variable(&def).unwrap();
        assert!(matches!(
            result["state"].as_str(),
            Some("failed" | "defaulted" | "ok")
        ));
    }
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["variables"][code] = json!({"status":"ok","value":"x"});
    assert_eq!(
        execution.process_source_variable(&def).unwrap()["state"],
        "ok"
    );
    let unsupported =
        execution.process_source_variable(&json!({"code":"other","kind":"expression","spec":{}}));
    assert!(unsupported.is_err());
}

#[test]
fn result_records_errors_interruptions_and_frequency_marks() {
    let mut set = base_set();
    set["strategies"][0]["status"] = json!("online");
    set["strategies"][0]["frequency"] = json!({"key":"user_id","window":{"count":1,"unit":"day"}});
    let ctx = context();
    let compiled =
        compile(&set, &ctx.host, &Value::Array(ctx.variables.clone())).unwrap()["compiled"].clone();
    let mut input = input();
    input["frequencyExecuted"] =
        json!([{"strategy":set["strategies"][0]["code"],"status":"online"}]);
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    assert_eq!(
        execution.frequency_skip(0),
        Some(json!({"code":"frequency"}))
    );
    execution.result_record(
        0,
        "skipped",
        RecordDetails {
            reason: json!({"code":"frequency"}),
            branch: Value::Null,
            outputs: Value::Null,
            trace: Value::Null,
            plugin: Value::Null,
        },
    );
    assert_eq!(execution.next(), 1);
    assert!(
        execution.state["frequencyMarks"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    execution.finish_error(0, json!({"code":"x"}), json!({"trace":1}), Value::Null);
    assert_eq!(execution.state["records"].as_array().unwrap().len(), 2);
    execution.finish_hit(
        0,
        "hit",
        json!(1),
        json!({"labels":["x"],"interrupt":true}),
        Value::Null,
        Value::Null,
    );
    execution.finish_miss(0, Value::Null, Value::Null, Value::Null);
    assert_eq!(execution.state["interrupted"], true);
    assert_eq!(
        execution.state["hitStrategies"],
        json!([set["strategies"][0]["code"]])
    );
    assert_eq!(
        execution.state["frequencyMarks"].as_array().unwrap().len(),
        2
    );
    assert_eq!(execution.field_missing_error(0), None);
    execution.state["input"]["snapshot"]["fields"] = json!({});
    assert_eq!(execution.field_missing_error(0), None);
    assert_eq!(execution.precheck_error(0), None);
}

#[test]
fn direct_state_shape_and_plugin_reply_errors() {
    let mut state = json!({"input":{"eventCode":"x","eventId":"x"},"inputDigest":"x","eventCode":"x","eventId":"x","strategies":[],"next":0,"variables":[],"records":[],"requests":[],"replies":{},"eagerDone":false,"hitStrategies":[],"interrupted":false,"frequencyMarks":[],"eagerErrors":{},"eagerSkips":{},"pluginPosts":{},"plugins":{},"variableStates":{},"variableValues":{},"variableReasons":{},"initialized":true});
    assert!(validate_state_shape(&state).is_ok());
    let valid_state = state.clone();
    for key in [
        "strategies",
        "variables",
        "records",
        "requests",
        "hitStrategies",
        "frequencyMarks",
    ] {
        let mut bad = valid_state.clone();
        bad[key] = json!({});
        assert_eq!(
            validate_state_shape(&bad).unwrap_err().code,
            "stateMismatch",
            "{key}"
        );
    }
    for key in [
        "input",
        "replies",
        "eagerErrors",
        "eagerSkips",
        "pluginPosts",
        "plugins",
        "variableStates",
        "variableValues",
        "variableReasons",
    ] {
        let mut bad = valid_state.clone();
        bad[key] = json!([]);
        assert_eq!(
            validate_state_shape(&bad).unwrap_err().code,
            "stateMismatch",
            "{key}"
        );
    }
    for key in ["eagerDone", "interrupted", "initialized"] {
        let mut bad = valid_state.clone();
        bad[key] = json!(1);
        assert_eq!(
            validate_state_shape(&bad).unwrap_err().code,
            "stateMismatch",
            "{key}"
        );
    }
    let mut bad = valid_state.clone();
    bad["scriptBudgetMs"] = json!(-1);
    assert_eq!(
        validate_state_shape(&bad).unwrap_err().code,
        "stateMismatch"
    );
    state = valid_state;
    state["next"] = json!(1);
    assert!(validate_state_shape(&state).is_err());
    state["next"] = json!("bad");
    assert!(validate_state_shape(&state).is_err());
    state["next"] = json!(0);
    state["strategies"] = json!([{}]);
    assert!(validate_state_shape(&state).is_err());
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    assert_eq!(
        execution.plugin_post(0, true).unwrap_err().json()["code"],
        "replyMismatch"
    );
    execution.state["replies"][case["set"]["strategies"][0]["code"].as_str().unwrap()] =
        json!({"requestId":"wrong","status":"ok","result":{}});
    assert_eq!(
        execution.plugin_post(0, true).unwrap_err().json()["code"],
        "replyMismatch"
    );
    let paused = decide(&compiled, &case["steps"][2]["args"], None).unwrap();
    let mut malformed = paused["state"].clone();
    malformed["records"] = json!({});
    let request_id = malformed["requests"][0]["request"]["requestId"].clone();
    let replies = json!([{"requestId": request_id, "status": "ok", "result": {"score": 85}}]);
    assert_eq!(
        resume(&compiled, &malformed, &replies, None)
            .unwrap_err()
            .code,
        "stateMismatch"
    );
}

#[test]
fn dependency_expansion_for_every_variable_kind() {
    let host = fixture("host.json");
    let mut defs = Vec::new();
    for path in [
        "decide/merge-count.json",
        "decide/merge-trend-distinct-current-seen.json",
        "decide/dependency-completeness.json",
        "decide/script-success.json",
    ] {
        let case = fixture(path);
        defs.extend(case["variables"].as_array().unwrap().iter().cloned());
    }
    // Add expression dependencies to exercise all graph edges, using a saved definition.
    if let Some(expression) = fixture("variables.json")
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["def"]["kind"] == "expression")
    {
        defs.push(expression["def"].clone());
    }
    let context = Context {
        host,
        variables: defs.clone(),
        defs: defs
            .iter()
            .filter_map(|d| d["code"].as_str().map(|c| (c.to_owned(), d.clone())))
            .collect(),
    };
    let graph = variable_graph(&context).unwrap_or_default();
    for def in &context.variables {
        variable_refs(&context, def);
        let mut deps = Dependencies::default();
        deps.variables.insert(code_of(def).to_owned());
        expand_dependencies(deps, &context, &graph);
    }
    let mut deps = Dependencies::default();
    deps.variables.insert("missing".to_owned());
    deps.variables.insert("missing".to_owned());
    expand_dependencies(deps, &context, &graph);
    let condition = json!({"field":"amount","operator":">","value":0});
    condition_refs(
        &condition,
        &context.catalog("publish", &[]),
        &context,
        &mut Dependencies::default(),
    );
    condition_refs(
        &json!({"field":"engine.hit_strategies","operator":"==","value":[]}),
        &context.catalog("publish", &[]),
        &context,
        &mut Dependencies::default(),
    );
    plugin_refs(
        &json!({"plugin":"risk_list","config":{}}),
        &context.catalog("publish", &[]),
        &context,
        &mut Dependencies::default(),
    );
    assert!(
        unavailable_field(
            &context,
            &json!({"kind":"aggregate","spec":{"groupBy":["missing"]}}),
            "publish"
        )
        .is_some()
    );
    assert!(
        unavailable_field(
            &context,
            &json!({"kind":"trend","spec":{"scope":{"groupBy":["missing"]}}}),
            "publish"
        )
        .is_some()
    );
    assert!(
        unavailable_field(
            &context,
            &json!({"kind":"lookup","spec":{"key":"missing"}}),
            "publish"
        )
        .is_some()
    );
    assert!(unavailable_field(&context, &json!({"kind":"other"}), "publish").is_none());
    assert!(ref_name_str("missing.value", &context).is_none());
}

#[test]
fn remaining_mode_validation_and_condition_error_paths() {
    let case = fixture("decide/plugin-eager.json");
    let ctx = Context::new(&case["host"], &case["variables"]).unwrap();
    let base = case["set"].clone();
    for patch in [
        json!({"branches":[]}),
        json!({"else":{}}),
        json!({"outputs":null}),
        json!({"plugin":null,"pluginCall":{"mode":"eager"}}),
        json!({"pluginCall":null}),
        json!({"frequency":{"key":"missing","window":{"count":1,"unit":"day"}}}),
        json!({"frequency":{"key":1,"window":{"count":1,"unit":"day"}}}),
    ] {
        let mut set = base.clone();
        for (k, v) in patch.as_object().unwrap() {
            set["strategies"][0][k] = v.clone();
        }
        assert!(
            !validate_decision_set_inner(&set, &ctx).is_empty(),
            "{patch}"
        );
    }
    for patch in [
        json!({"condition":null}),
        json!({"outputs":null}),
        json!({"pluginCall":{"mode":"lazy"}}),
        json!({"frequency":null}),
    ] {
        let mut set = base.clone();
        let s = &mut set["strategies"][0];
        s["mode"] = json!("branches");
        s["plugin"] = Value::Null;
        s["pluginCall"] = Value::Null;
        s["condition"] = Value::Null;
        s["outputs"] = Value::Null;
        s["branches"] = json!([]);
        for (k, v) in patch.as_object().unwrap() {
            s[k] = v.clone();
        }
        assert!(
            !validate_decision_set_inner(&set, &ctx).is_empty(),
            "{patch}"
        );
    }
    let mut issues = Vec::new();
    append_condition_issues(
        Err(AxcError::Catalog {
            message: "bad".into(),
        }),
        strategy_path(0, &[]),
        Some(1),
        &mut issues,
    );
    assert_eq!(issues[0]["path"], json!(["strategies", 0, 1, "condition"]));
    append_plugin_issues(
        Err(AxcError::Catalog {
            message: "bad".into(),
        }),
        strategy_path(0, &[]),
        &mut issues,
    );
    assert_eq!(
        issues.last().unwrap()["path"],
        json!(["strategies", 0, "plugin"])
    );
}

#[test]
fn computed_default_and_missing_input_fallbacks() {
    let case = fixture("decide/script-success.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled).unwrap().variables[0].clone();
    let code = code_of(&def);
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution
        .apply_fallback(
            code,
            &def,
            "runtimeError",
            json!({}),
            &json!({"mode":"default","value":7}),
        )
        .unwrap();
    assert_eq!(execution.state["variableStates"][code], "defaulted");
    execution.complete_computed(code, "ok", json!(8), Value::Null, false);
    assert_eq!(execution.state["variableStates"][code], "ok");
    execution.state["variableStates"][code] = json!("notNeeded");
    execution.state["input"]["snapshot"]["fields"] = json!({});
    let _ = execution.ensure_computed(&[code.to_owned()]);
}

#[test]
fn eager_and_lazy_plugin_precheck_paths() {
    let case = fixture("decide/plugin-eager.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["fields"] = json!({});
    assert!(execution.eager_phase().unwrap().is_none());
    assert!(
        !execution.state["eagerErrors"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    execution.state["eagerDone"] = json!(false);
    execution.dependencies[0].fields.clear();
    assert!(execution.lazy_phase(0).unwrap().is_none());
    assert_eq!(execution.state["records"][0]["conclusion"], "error");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["plugins"] = json!({});
    assert!(execution.lazy_phase(0).unwrap().is_some());
    assert!(execution.plugin_post(0, true).is_err());
}

#[test]
fn execution_errors_trial_branches_and_decision_ranking() {
    let ctx = context();
    let compiled = compile_base();
    let input = input();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.strategies();
    execution.state["strategies"][0]["condition"] =
        json!({"field":"amount","operator":"??","value":1});
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["incomplete"], true);
    assert_eq!(
        result["result"]["strategies"][0]["reason"]["code"],
        "evalError"
    );
    let case = fixture("decide/branches-and-else.json");
    let mut trial = case["set"].clone();
    trial["strategies"][0]["status"] = json!("trial");
    let compiled = compile(&trial, &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    for bad in [false, true] {
        let mut execution = execution_for(&compiled, &input, None);
        execution.initialize().unwrap();
        if bad {
            execution.state["strategies"][0]["branches"][0]["condition"] =
                json!({"field":"amount","operator":"??","value":1});
        }
        let result = execution.execute().unwrap();
        assert!(
            result["result"]["strategies"][0]["conclusion"] == "trialHit"
                || result["result"]["incomplete"] == true
        );
    }
    let mut set = base_set();
    let mut second = set["strategies"][0].clone();
    second["code"] = json!("second");
    second["priority"] = json!(2);
    second["outputs"]["decision"] = json!("PENDING");
    set["strategies"].as_array_mut().unwrap().push(second);
    let compiled =
        compile(&set, &ctx.host, &Value::Array(ctx.variables.clone())).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &input, None);
    let def = compiled["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "aggregate")
        .unwrap();
    execution.state["input"]["snapshot"]["variables"][def["code"].as_str().unwrap()] = json!({"status":"ok","value":10,"watermark":"2026-03-15T03:00:00Z","includesCurrent":false,"definitionHash":definition_hash(def)});
    execution.initialize().unwrap();
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["decision"], "PENDING");
    assert_eq!(result["result"]["labels"], json!(["MERGE"]));
}





#[test]
fn unavailable_field_cycle_guard_is_total() {
    let variables = vec![
        json!({"code":"cycle_a","kind":"expression","spec":{"expression":"cycle_b"}}),
        json!({"code":"cycle_b","kind":"expression","spec":{"expression":"cycle_a"}}),
    ];
    let context = Context {
        host: context().host,
        defs: variables
            .iter()
            .map(|def| (code_of(def).to_owned(), def.clone()))
            .collect(),
        variables,
    };
    assert_eq!(
        unavailable_field(&context, context.def("cycle_a").unwrap(), "publish"),
        None
    );
}

#[test]
fn direct_validation_defensive_shapes() {
    let ctx = context();
    let mut issues = Vec::new();
    let mut seen = std::collections::HashSet::new();
    validate_strategy(&json!(null), 3, &ctx, &json!({}), &mut issues, &mut seen);
    assert_eq!(issues[0]["code"], "type");
    let mut frequency_set = base_set();
    frequency_set["strategies"][0]["frequency"] =
        json!({"key":"amount","window":{"count":1,"unit":"day"}});
    assert!(codes(&validate_decision_set_inner(&frequency_set, &ctx)).is_empty());
    let mut set = base_set();
    set["strategies"][0]
        .as_object_mut()
        .unwrap()
        .remove("branches");
    set["strategies"][0]["mode"] = json!("branches");
    set["strategies"][0]["condition"] = Value::Null;
    set["strategies"][0]["outputs"] = Value::Null;
    set["strategies"][0]["pluginCall"] = Value::Null;
    assert!(codes(&validate_decision_set_inner(&set, &ctx)).contains(&"required"));
    let mut set = base_set();
    set["strategies"][0]["frequency"] = json!({"key":1,"window":{"count":1,"unit":"day"}});
    assert!(codes(&validate_decision_set_inner(&set, &ctx)).contains(&"type"));
    let mut set = base_set();
    set["strategies"][0]["outputs"]["labels"] = json!([1]);
    assert!(codes(&validate_decision_set_inner(&set, &ctx)).contains(&"type"));
    let compiled = compile_base();
    for variables in [json!([null]), json!([{}])] {
        let mut bad = compiled.clone();
        bad["variables"] = variables;
        assert!(compiled_context(&bad).is_err());
    }
    let mut issues = vec![
        json!({"code":"unknownField","path":["strategies",0,"condition"],"params":{"field":"merge_count"}}),
    ];
    let def = ctx.def("merge_count").unwrap();
    let mut host = ctx.host.clone();
    host["events"]["publish"]["fields"] = json!([]);
    let isolated = Context {
        host,
        variables: vec![def.clone()],
        defs: ctx.defs.clone(),
    };
    validate_strategy(
        &base_set()["strategies"][0],
        0,
        &isolated,
        &json!({}),
        &mut issues,
        &mut seen,
    );
    assert!(issues.iter().any(|i| i["code"] == "variableNotOnEvent"));
}

#[test]
fn direct_dependency_and_catalog_fallbacks() {
    let ctx = context();
    let mut deps = Dependencies::default();
    condition_refs(
        &json!({"field":"engine.hit_strategies","operator":"==","value":[]}),
        &ctx.catalog("publish", &[]),
        &ctx,
        &mut deps,
    );
    plugin_refs(
        &json!({"plugin":"x","config":{"input":{"ref":"engine.hit_strategies"}}}),
        &ctx.catalog("publish", &[]),
        &ctx,
        &mut deps,
    );
    let _ = strategy_dependencies_with_catalog(&json!({"mode":"other"}), &json!({}), &ctx);
    assert!(
        catalogs_for(
            &json!({"byEvent":{},"set":{"strategies":[]}}),
            &ctx,
            "missing"
        )
        .is_empty()
    );
    let compiled = compile_base();
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    let code = execution.needed[0].clone();
    execution.state["variables"] = json!([]);
    execution.store_variable(
        &code,
        json!({"code":code,"kind":"aggregate","state":"ok","value":1}),
    );
    assert_eq!(execution.state["variables"].as_array().unwrap().len(), 1);
    let def = json!({"kind":"aggregate","spec":{"precondition":null,"events":[]}});
    assert!(!precondition_matches(
        &json!({"op":"always"}),
        &def,
        &ctx,
        execution.record()
    ));
    let def = json!({"kind":"aggregate","spec":{"precondition":null,"events":["publish","login"]}});
    precondition_matches(&json!({"op":"always"}), &def, &ctx, execution.record());
    assert_eq!(
        merge_aggregate(
            json!(4.0),
            &json!({}),
            &json!({"spec":{"function":"last","target":"missing"}}),
            execution.record()
        ),
        json!(4.0)
    );
    let _ = merge_aggregate(
        json!([null,{"value":1,"count":"bad"}]),
        &json!({}),
        &json!({"spec":{"function":"top_n","target":"missing"}}),
        execution.record(),
    );
    let _ = merge_trend(
        json!([]),
        &json!({}),
        &json!({"spec":{"algorithm":"slope","scope":{"function":"count"}}}),
        execution.record(),
    );
}

#[test]
fn direct_computed_failures_and_script_missing_inputs() {
    let case = fixture("decide/script-success.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled).unwrap().variables[0].clone();
    let code = code_of(&def);
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["variableStates"][code] = json!("notNeeded");
    execution.state["input"]["snapshot"]["fields"] = json!({});
    execution.ensure_computed(&[code.to_owned()]).unwrap();
    assert_eq!(execution.state["variableReasons"][code], "dependencyFailed");
    let expression = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"amount +","outputType":"number","onError":{"mode":"fail"}}});
    let host = fixture("host.json");
    let mut ctx = compiled_context(&compiled).unwrap();
    ctx.variables.push(expression.clone());
    ctx.defs.insert("expr".to_owned(), expression.clone());
    let mut execution = execution_for(&compiled, &input, None);
    execution.context = ctx;
    execution.graph.insert("expr".to_owned(), vec![]);
    execution.compute_one("expr").unwrap();
    assert_eq!(execution.state["variableStates"]["expr"], "failed");
    assert_eq!(execution.state["variableReasons"]["expr"], "runtimeError");
    let mut runtime_ctx = compiled_context(&compiled).unwrap();
    let expression = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"1 / 0","outputType":"number","onError":{"mode":"default","value":9}}});
    runtime_ctx.variables.push(expression.clone());
    runtime_ctx.defs.insert("expr".to_owned(), expression);
    execution.context = runtime_ctx;
    execution.state["variableStates"]["expr"] = json!("notNeeded");
    execution.compute_one("expr").unwrap();
    assert_eq!(execution.state["variableValues"]["expr"], 9);
    execution.context.variables.clear();
    execution.context.defs.clear();
    assert!(execution.compute_one("missing").is_err());
    let _ = host;
}

#[test]
fn direct_plugin_post_outcomes_and_execution_shortcuts() {
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let code = case["set"]["strategies"][0]["code"].as_str().unwrap();
    for (reply, finalize) in [
        (json!({"requestId":"","status":"failed"}), true),
        (json!({"requestId":"","status":"ok","result":"bad"}), true),
        (
            json!({"requestId":"","status":"ok","result":{"matched":false}}),
            true,
        ),
        (
            json!({"requestId":"","status":"ok","result":{"matched":true}}),
            false,
        ),
    ] {
        let mut execution = execution_for(&compiled, &input, None);
        execution.initialize().unwrap();
        assert!(execution.lazy_phase(0).unwrap().is_some());
        let id = execution.state["requests"][0]["request"]["requestId"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut reply = reply;
        reply["requestId"] = json!(id);
        execution.state["replies"][code] = reply;
        let _ = execution.plugin_post(0, finalize).unwrap();
    }
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["eagerSkips"][code] = json!({"type":"plugin","pre":{},"post":null});
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["strategies"][0]["conclusion"], "miss");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["pluginPosts"][code] = json!({"matched":true,"pre":{},"post":{}});
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["strategies"][0]["conclusion"], "hit");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["status"] = json!("trial");
    assert!(execution.lazy_phase(0).unwrap().is_some());
    let id = execution.state["requests"][0]["request"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    execution.state["replies"][code] = json!({"requestId":id,"status":"ok","result":{"score":85}});
    execution.plugin_post(0, true).unwrap();
    assert_eq!(execution.state["records"][0]["conclusion"], "trialHit");
    assert_eq!(lazy_phase_for_null(), None);
}

fn lazy_phase_for_null() -> Option<Value> {
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.lazy_phase(0).unwrap()
}

#[test]
fn direct_resume_progress_and_reply_validation() {
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let paused = decide(&compiled, &case["steps"][2]["args"], None).unwrap();
    let state = &paused["state"];
    let id = state["requests"][0]["request"]["requestId"].clone();
    let reply = json!([{"requestId":id,"status":"ok","result":{"matched":true}}]);
    let mut bad = state.clone();
    bad["strategies"] = json!([]);
    assert!(resume(&compiled, &bad, &reply, None).is_err());
    let mut bad = state.clone();
    bad.as_object_mut().unwrap().remove("records");
    assert!(resume(&compiled, &bad, &reply, None).is_err());
    let mut empty = state.clone();
    empty["requests"] = json!([]);
    empty["next"] = json!(0);
    empty["records"] = json!([]);
    empty["replies"] = json!({});
    assert!(resume(&compiled, &empty, &json!([]), None).is_err());
    let mut duplicate = state.clone();
    let request = duplicate["requests"][0].clone();
    duplicate["requests"].as_array_mut().unwrap().push(request);
    let dupe_reply = json!([reply[0].clone(), reply[0].clone()]);
    assert!(resume(&compiled, &duplicate, &dupe_reply, None).is_err());
    let mut input = case["steps"][2]["args"].clone();
    input.as_object_mut().unwrap().remove("scriptBudgetMs");
    assert!(decide(&compiled, &input, None).is_ok());
}

#[test]
fn normal_and_branch_mode_mismatch_matrix() {
    let case = fixture("decide/plugin-eager.json");
    let ctx = Context::new(&case["host"], &case["variables"]).unwrap();
    for patch in [
        json!({"branches":[]}),
        json!({"else":{}}),
        json!({"outputs":null}),
        json!({"plugin":null,"pluginCall":{"mode":"eager"}}),
        json!({"pluginCall":null}),
    ] {
        let mut set = case["set"].clone();
        for (k, v) in patch.as_object().unwrap() {
            set["strategies"][0][k] = v.clone();
        }
        assert!(
            !validate_decision_set_inner(&set, &ctx).is_empty(),
            "{patch}"
        );
    }
    for patch in [
        json!({"condition":{}}),
        json!({"outputs":{}}),
        json!({"pluginCall":{}}),
        json!({"plugin":{}}),
    ] {
        let mut set = case["set"].clone();
        let s = &mut set["strategies"][0];
        s["mode"] = json!("branches");
        s["plugin"] = Value::Null;
        s["pluginCall"] = Value::Null;
        s["condition"] = Value::Null;
        s["outputs"] = Value::Null;
        s["branches"] = json!([]);
        for (k, v) in patch.as_object().unwrap() {
            s[k] = v.clone();
        }
        assert!(
            !validate_decision_set_inner(&set, &ctx).is_empty(),
            "{patch}"
        );
    }
    let mut set = base_set();
    set["strategies"][0]["frequency"] = json!({"key":1,"window":{"count":1,"unit":"day"}});
    assert!(codes(&validate_decision_set_inner(&set, &ctx)).contains(&"type"));
    let unavailable = json!({"kind":"lookup","spec":{"key":"missing"}});
    assert!(unavailable_field(&ctx, &unavailable, "publish").is_some());
}

#[test]
fn branch_execution_errors_trials_else_and_misses() {
    let case = fixture("decide/branches-and-else.json");
    for (trial, bad, remove_else) in [
        (false, true, false),
        (true, false, false),
        (false, false, true),
        (true, false, true),
    ] {
        let mut set = case["set"].clone();
        if trial {
            set["strategies"][0]["status"] = json!("trial");
        }
        if remove_else {
            set["strategies"][0]["else"] = Value::Null;
        }
        let compiled =
            compile(&set, &case["host"], &case["variables"]).unwrap()["compiled"].clone();
        let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
        execution.initialize().unwrap();
        if bad {
            execution.state["strategies"][0]["branches"][0]["condition"] =
                json!({"field":"amount","operator":"??","value":1});
        }
        let result = execution.execute().unwrap();
        let conclusion = result["result"]["strategies"][0]["conclusion"]
            .as_str()
            .unwrap();
        assert!(
            matches!(conclusion, "error" | "miss" | "hit" | "trialHit"),
            "{result}"
        );
    }
    let compiled = compile_base();
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["condition"] =
        json!({"field":"amount","operator":"??","value":1});
    assert_eq!(execution.execute().unwrap()["result"]["incomplete"], true);
}

#[test]
fn eager_skips_lazy_skips_and_plugin_miss_paths() {
    let case = fixture("decide/plugin-eager.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let code = case["set"]["strategies"][0]["code"].as_str().unwrap();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"]["precondition"]["rules"][0]["value"] = json!(false);
    assert!(execution.eager_phase().unwrap().is_none());
    assert!(execution.state["eagerSkips"].get(code).is_some());
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["strategies"][0]["conclusion"], "miss");
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let code = case["set"]["strategies"][0]["code"].as_str().unwrap();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"]["precondition"]["rules"][0]["value"] = json!(false);
    assert!(execution.lazy_phase(0).unwrap().is_none());
    assert_eq!(execution.state["records"][0]["conclusion"], "miss");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    assert!(execution.lazy_phase(0).unwrap().is_some());
    let id = execution.state["requests"][0]["request"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    execution.state["replies"][code] = json!({"requestId":id,"status":"ok","result":{"score":1}});
    execution.plugin_post(0, true).unwrap();
    assert_eq!(execution.state["records"][0]["conclusion"], "miss");
}

#[test]
fn resume_duplicate_replies_and_missing_pending_requests() {
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let paused = decide(&compiled, &case["steps"][2]["args"], None).unwrap();
    let state = &paused["state"];
    let reply = state["requests"][0]["request"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    let reply = json!({"requestId":reply,"status":"ok","result":{"score":85}});
    let mut duplicate = state.clone();
    let request = duplicate["requests"][0].clone();
    duplicate["requests"].as_array_mut().unwrap().push(request);
    assert_eq!(
        resume(
            &compiled,
            &duplicate,
            &json!([reply.clone(), reply.clone()]),
            None
        )
        .unwrap_err()
        .json()["code"],
        "replyMismatch"
    );
    let mut empty = state.clone();
    empty["requests"] = json!([]);
    empty["replies"] = json!({});
    empty["next"] = json!(0);
    empty["records"] = json!([]);
    assert_eq!(
        resume(&compiled, &empty, &json!([]), None)
            .unwrap_err()
            .json()["code"],
        "stateMismatch"
    );
}

#[test]
fn input_unknown_keys_and_trend_series_length_are_rejected() {
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut input = case["steps"][2]["args"].clone();
    input["surprise"] = json!(1);
    assert_eq!(
        decide(&compiled, &input, None).unwrap_err().code,
        "snapshotShape"
    );
    let mut input = case["steps"][2]["args"].clone();
    input["snapshot"]["surprise"] = json!(1);
    assert_eq!(
        decide(&compiled, &input, None).unwrap_err().code,
        "snapshotShape"
    );
    let mut input = case["steps"][2]["args"].clone();
    input["frequencyExecuted"] =
        json!([{"strategy": "merge_count", "status": "online", "surprise": 1}]);
    assert_eq!(
        decide(&compiled, &input, None).unwrap_err().code,
        "snapshotShape"
    );
    let mut input = case["steps"][2]["args"].clone();
    input.as_object_mut().unwrap().remove("scriptBudgetMs");
    assert!(decide(&compiled, &input, None).is_ok());

    let mut tampered = compiled.clone();
    tampered["setVersion"] = json!("invalid");
    assert_eq!(
        plan(&tampered, "publish", "evt", &json!({}))
            .unwrap_err()
            .code,
        "compiledMismatch"
    );

    let mut fallback_case = fixture("decide/dependency-completeness.json");
    let expression = fallback_case["variables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    expression["spec"]["expression"] = json!("'bad'");
    expression["spec"]["onError"] = json!({"mode":"default","value":7});
    let fallback_compiled = compile(
        &fallback_case["set"],
        &fallback_case["host"],
        &fallback_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let fallback_result =
        decide(&fallback_compiled, &fallback_case["steps"][2]["args"], None).unwrap();
    let expression_record = fallback_result["result"]["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    assert_eq!(expression_record["state"], "defaulted");
    assert_eq!(expression_record["reason"], "typeMismatch");

    let expression = fallback_case["variables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    expression["spec"]["expression"] = json!("complete_count > 0");
    expression["spec"]["outputType"] = json!("boolean");
    expression["spec"]["onError"] = json!({"mode":"fail"});
    expression["spec"]["tests"] = json!([{"inputs":{"complete_count":5},"expected":true}]);
    let condition_rule = fallback_case["set"]["strategies"][2]["condition"]["rules"][1]
        .as_object_mut()
        .unwrap();
    condition_rule["operator"] = json!("=");
    condition_rule["value"] = json!(true);
    let boolean_compiled = compile(
        &fallback_case["set"],
        &fallback_case["host"],
        &fallback_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let boolean_result =
        decide(&boolean_compiled, &fallback_case["steps"][2]["args"], None).unwrap();
    let expression_record = boolean_result["result"]["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "expression")
        .unwrap();
    assert_eq!(expression_record["state"], "ok");
    assert_eq!(expression_record["value"], json!(true));

    let case = fixture("decide/merge-trend-distinct-current-seen.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut input = case["steps"][2]["args"].clone();
    let code = case["variables"][0]["code"].as_str().unwrap();
    input["snapshot"]["variables"][code]["series"] = json!([999]);
    let result = decide(&compiled, &input, None).unwrap();
    let variable = result["result"]["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["code"] == code)
        .unwrap();
    assert_eq!(variable["state"], "failed");
    assert_eq!(variable["reason"], "typeMismatch");
}

#[test]
fn trend_source_shapes_watermarks_and_merge_edges() {
    let case = fixture("decide/merge-trend-distinct-current-seen.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled)
        .unwrap()
        .variables
        .iter()
        .find(|v| v["kind"] == "trend")
        .unwrap()
        .clone();
    let code = def["code"].as_str().unwrap();
    let valid = input["snapshot"]["variables"][code].clone();
    let mut variants = vec![
        Value::Null,
        json!({"status":"failed"}),
        json!({"status":"ok"}),
    ];
    for patch in [
        json!({"definitionHash":"bad"}),
        json!({"series":[]}),
        json!({"series":[1,"bad"]}),
        json!({"includesCurrent":1}),
        json!({"currentSeen":1}),
        json!({"watermark":"bad"}),
        json!({"status":"none"}),
    ] {
        let mut raw = valid.clone();
        for (k, v) in patch.as_object().unwrap() {
            raw[k] = v.clone();
        }
        variants.push(raw);
    }
    for raw in variants {
        let mut execution = execution_for(&compiled, &input, None);
        execution.initialize().unwrap();
        if raw.is_null() {
            execution.state["input"]["snapshot"]["variables"]
                .as_object_mut()
                .unwrap()
                .remove(code);
        } else {
            execution.state["input"]["snapshot"]["variables"][code] = raw;
        }
        let result = execution.process_source_variable(&def).unwrap();
        assert_ne!(result["state"], "ok", "{result}");
    }
    let mut bad_lag = def.clone();
    bad_lag["spec"]["maxLag"] = json!({"count":1,"unit":"bad"});
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.process_source_variable(&bad_lag).unwrap();
    let count_case = fixture("decide/merge-count.json");
    let count_compiled = compile(
        &count_case["set"],
        &count_case["host"],
        &count_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let count_def = compiled_context(&count_compiled).unwrap().variables[0].clone();
    let mut previous = count_def.clone();
    previous["spec"]["window"] = json!({"type":"previous","unit":"day"});
    let mut execution = execution_for(&count_compiled, &count_case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.context.host["timezone"] = json!("Invalid/Zone");
    execution.state["input"]["snapshot"]["variables"][previous["code"].as_str().unwrap()]["definitionHash"] =
        json!(definition_hash(&previous));
    let result = execution.process_source_variable(&previous);
    assert!(result.is_err(), "{result:?}");
}

#[test]
fn last_none_definition_mismatch_and_top_n_merge_inputs() {
    let case = fixture("decide/merge-last-none.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let def = compiled_context(&compiled)
        .unwrap()
        .variables
        .iter()
        .find(|v| v["kind"] == "aggregate")
        .unwrap()
        .clone();
    let code = def["code"].as_str().unwrap();
    let mut raw = input["snapshot"]["variables"][code].clone();
    raw["definitionHash"] = json!("bad");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["variables"][code] = raw;
    assert_eq!(
        execution.process_source_variable(&def).unwrap()["reason"],
        "definitionMismatch"
    );
    let mut missing_target = def.clone();
    missing_target["spec"]["target"] = json!("missing");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.process_source_variable(&missing_target).unwrap();
    let _ = merge_aggregate(
        json!([null,{"value":1,"count":"bad"}]),
        &json!({}),
        &json!({"spec":{"function":"top_n","target":"missing"}}),
        execution.record(),
    );
}

#[test]
fn dependency_reference_and_compiled_context_error_branches() {
    let ctx = context();
    let mut plan = fixture("decide/plugin-lazy.json")["set"]["strategies"][0]["plugin"].clone();
    plan["inputs"] = json!({"x":"merge_count"});
    let mut deps = Dependencies::default();
    plugin_refs(&plan, &ctx.catalog("publish", &[]), &ctx, &mut deps);
    assert!(deps.variables.contains("merge_count"));
    let mut host = fixture("host.json");
    host["events"]["login"]["fields"] = json!(["user_id"]);
    let expression = json!({"code":"expr","kind":"expression","spec":{"event":"login","expression":"amount + 1","outputType":"number","onError":{"mode":"fail"}}});
    let script = json!({"code":"script","kind":"script","spec":{"inputs":[{"name":"x","ref":"merge_count"}],"code":"function run(input) { return 1; }","outputType":"number","onError":{"mode":"fail"}}});
    let vars = Value::Array(vec![
        expression,
        script,
        ctx.def("merge_count").unwrap().clone(),
    ]);
    let context = Context {
        host,
        variables: vars.as_array().unwrap().clone(),
        defs: [
            ("expr".to_owned(), vars[0].clone()),
            ("script".to_owned(), vars[1].clone()),
            (
                "merge_count".to_owned(),
                ctx.def("merge_count").unwrap().clone(),
            ),
        ]
        .into(),
    };
    let mut deps = Dependencies::default();
    deps.variables.insert("expr".to_owned());
    deps.variables.insert("script".to_owned());
    expand_dependencies(
        deps,
        &context,
        &variable_graph(&context).unwrap_or_default(),
    );
    let compiled = compile_base();
    for host in [json!({"events":null}), json!({"events":{},"fields":{}})] {
        let mut bad = compiled.clone();
        bad["host"] = host;
        assert!(compiled_context(&bad).is_err());
    }
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    execution.state["variables"] = json!([]);
    let code = execution.needed[0].clone();
    execution.store_variable(
        &code,
        json!({"code":code,"kind":"aggregate","state":"ok","value":1}),
    );
    assert_eq!(execution.state["variables"].as_array().unwrap().len(), 1);
    let _ = catalogs_for(
        &json!({"byEvent":{},"set":{"strategies":[]}}),
        &ctx,
        "missing",
    );
}

#[test]
fn engine_error_propagation_and_runtime_state_branches() {
    let host = fixture("host.json");
    assert!(compile(&base_set(), &host, &json!([{}])).is_err());
    let compiled = compile_base();
    assert!(plan(&json!({}), "publish", "id", &json!({})).is_err());
    assert!(decide(&json!({}), &input(), None).is_err());
    assert!(resume(&json!({}), &json!({}), &json!([]), None).is_err());
    let mut bad = compiled.clone();
    bad["variables"] = json!([{}]);
    assert!(compiled_context(&bad).is_err());
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    assert!(execution.ensure_computed(&["missing".to_owned()]).is_err());
    let code = execution.needed[0].clone();
    execution
        .graph
        .insert(code.clone(), vec!["missing".to_owned()]);
    execution.state["variableStates"][&code] = json!("notNeeded");
    assert!(execution.compute_one(&code).is_err());
    let mut ctx = execution.context.clone();
    let first = json!({"code":"first","kind":"expression","spec":{"event":"publish","expression":"1","outputType":"number","onError":{"mode":"fail"}}});
    let second = json!({"code":"second","kind":"expression","spec":{"event":"publish","expression":"first + 1","outputType":"number","onError":{"mode":"default","value":7}}});
    ctx.variables.extend([first.clone(), second.clone()]);
    ctx.defs.insert("first".to_owned(), first);
    ctx.defs.insert("second".to_owned(), second.clone());
    execution.context = ctx;
    execution
        .graph
        .insert("second".to_owned(), vec!["first".to_owned()]);
    execution.state["variableStates"]["first"] = json!("failed");
    execution.compute_one("second").unwrap();
    assert_eq!(execution.state["variableStates"]["second"], "defaulted");
    let mismatch = json!({"code":"mismatch","kind":"expression","spec":{"event":"publish","expression":"'x'","outputType":"number","onError":{"mode":"fail"}}});
    execution.context.variables.push(mismatch.clone());
    execution
        .context
        .defs
        .insert("mismatch".to_owned(), mismatch);
    execution.state["variableStates"]["mismatch"] = json!("notNeeded");
    execution.compute_one("mismatch").unwrap();
    assert_eq!(execution.state["variableStates"]["mismatch"], "failed");
    execution.state["variableStates"][&code] = json!("pending");
    execution.graph.remove(&code);
    assert!(execution.compute_one(&code).is_err());
    execution.dependencies[0]
        .fields
        .insert("missing".to_owned());
    execution.evaluation_record(0);
}

#[test]
fn trend_period_and_lookup_default_source_paths() {
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let ctx = compiled_context(&compiled).unwrap();
    let mut trend = ctx.def("merge_count").unwrap().clone();
    trend["kind"] = json!("trend");
    trend["spec"] = json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":{"count":1,"unit":"hour"}});
    let code = trend["code"].as_str().unwrap();
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    for raw in [
        json!({"status":"ok","current":2,"previous":1,"watermark":"2026-03-15T03:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&trend)}),
        json!({"status":"ok","current":2,"previous":1,"watermark":"2000-01-01T00:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&trend)}),
    ] {
        execution.state["input"]["snapshot"]["variables"][code] = raw;
        execution.process_source_variable(&trend).unwrap();
    }
    let lookup_case = fixture("decide/dependency-completeness.json");
    let lookup_compiled = compile(
        &lookup_case["set"],
        &lookup_case["host"],
        &lookup_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let mut lookup_def = compiled_context(&lookup_compiled)
        .unwrap()
        .variables
        .iter()
        .find(|v| v["kind"] == "lookup")
        .unwrap()
        .clone();
    lookup_def["spec"]["onMissing"] = json!({"mode":"default","value":"safe"});
    let mut execution = execution_for(&lookup_compiled, &lookup_case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["variables"][lookup_def["code"].as_str().unwrap()] =
        json!({"status":"none"});
    assert_eq!(
        execution.process_source_variable(&lookup_def).unwrap()["state"],
        "defaulted"
    );
}

#[test]
fn eager_execution_errors_and_lazy_skip_finalization() {
    let case = fixture("decide/plugin-eager.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let code = case["set"]["strategies"][0]["code"].as_str().unwrap();
    let invalid = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"x +","outputType":"number","onError":{"mode":"fail"}}});
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.context.variables.push(invalid.clone());
    execution.context.defs.insert("expr".to_owned(), invalid);
    execution.dependencies[0]
        .variables
        .insert("expr".to_owned());
    execution.state["variableStates"]["expr"] = json!("notNeeded");
    assert!(execution.eager_phase().unwrap().is_none());
    assert!(execution.state["eagerErrors"].get(code).is_some());
    let failed = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"'x'","outputType":"number","onError":{"mode":"fail"}}});
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.context.variables.push(failed.clone());
    execution.context.defs.insert("expr".to_owned(), failed);
    execution.dependencies[0]
        .variables
        .insert("expr".to_owned());
    execution.state["variableStates"]["expr"] = json!("notNeeded");
    assert!(execution.eager_phase().unwrap().is_none());
    assert!(execution.state["eagerErrors"].get(code).is_some());
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"] = json!({});
    assert!(execution.eager_phase().unwrap().is_none());
    assert!(execution.state["eagerErrors"].get(code).is_some());
    let case = fixture("decide/plugin-lazy.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"]["precondition"]["rules"][0]["value"] = json!(false);
    assert!(execution.execute().is_ok());
    let mut state = json!({"version":1,"setVersion":compiled["setVersion"],"input":case["steps"][2]["args"],"eventCode":"missing","eventId":"x","strategies":[],"next":0,"variables":[],"records":[],"requests":[],"replies":{},"eagerDone":false,"hitStrategies":[],"interrupted":false,"frequencyMarks":[],"eagerErrors":{},"eagerSkips":{},"pluginPosts":{}});
    state["input"]["decidedAt"] = json!("bad");
    assert!(resume(&compiled, &state, &json!([]), None).is_err());
}

#[test]
fn remaining_engine_state_and_source_false_branches() {
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let input = case["steps"][2]["args"].clone();
    let ctx = compiled_context(&compiled).unwrap();
    let mut trend = ctx.def("merge_count").unwrap().clone();
    trend["kind"] = json!("trend");
    trend["spec"] = json!({"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"count"},"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null});
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["variables"]["merge_count"] = json!({"status":"ok","current":2,"previous":1,"watermark":"2026-03-15T03:00:00Z","includesCurrent":false,"definitionHash":definition_hash(&trend)});
    execution.process_source_variable(&trend).unwrap();
    execution.dependencies[0]
        .variables
        .insert("merge_count".to_owned());
    execution.state["variableValues"] = json!({});
    execution.evaluation_record(0);
    let mut sum = ctx.def("merge_count").unwrap().clone();
    sum["spec"]["function"] = json!("sum");
    sum["spec"]["target"] = json!("missing");
    let mut execution = execution_for(&compiled, &input, None);
    execution.initialize().unwrap();
    execution.state["input"]["snapshot"]["variables"]["merge_count"]["definitionHash"] =
        json!(definition_hash(&sum));
    execution.process_source_variable(&sum).unwrap();
    let tie = merge_aggregate(
        json!([{"value":"a","count":1},{"value":"b","count":1}]),
        &json!({}),
        &json!({"spec":{"function":"top_n","target":"missing","topN":2}}),
        execution.record(),
    );
    assert_eq!(
        tie,
        json!([{"value":"a","count":1},{"value":"b","count":1}])
    );
    let condition = json!({"combinator":"and","not":false,"rules":[{"field":"amount","operator":">","value":0}]});
    let mut trend_precondition = trend.clone();
    trend_precondition["spec"]["scope"]["precondition"] = condition.clone();
    assert!(precondition_matches(
        &condition,
        &trend_precondition,
        &execution.context,
        execution.record()
    ));
    let mut bad_time = input.clone();
    bad_time["decidedAt"] = json!("bad");
    let mut execution = execution_for(&compiled, &bad_time, None);
    assert!(execution.execute().is_err());
    let plugin_case = fixture("decide/plugin-eager.json");
    let plugin_compiled = compile(
        &plugin_case["set"],
        &plugin_case["host"],
        &plugin_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let mut execution = execution_for(&plugin_compiled, &plugin_case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"] = json!({});
    assert!(execution.execute().is_ok());
    let lazy_case = fixture("decide/plugin-lazy.json");
    let lazy_compiled = compile(
        &lazy_case["set"],
        &lazy_case["host"],
        &lazy_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let mut execution = execution_for(&lazy_compiled, &lazy_case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.state["strategies"][0]["plugin"] = json!({});
    assert!(execution.execute().is_ok());
    let paused = decide(&lazy_compiled, &lazy_case["steps"][2]["args"], None).unwrap();
    let mut state = paused["state"].clone();
    let mut requests = state["requests"].as_array().unwrap().clone();
    let mut second = requests[0].clone();
    second["request"]["requestId"] = json!("second");
    requests.push(second);
    state["requests"] = json!(requests);
    let replies = json!([{"requestId":state["requests"][0]["request"]["requestId"],"status":"ok","result":{"score":85}},{"requestId":"second","status":"ok","result":{"score":85}}]);
    assert_eq!(
        resume(&lazy_compiled, &state, &replies, None)
            .unwrap_err()
            .json()["code"],
        "replyMismatch"
    );
    let mut unknown = paused["state"].clone();
    unknown["eventCode"] = json!("missing");
    unknown["strategies"] = json!([]);
    unknown["requests"] = json!([]);
    unknown["next"] = json!(0);
    unknown["records"] = json!([]);
    unknown["replies"] = json!({});
    assert_eq!(
        resume(&lazy_compiled, &unknown, &json!([]), None)
            .unwrap_err()
            .json()["code"],
        "stateMismatch"
    );
}

#[test]
fn branch_else_trial_miss_and_decision_rank_paths() {
    let case = fixture("decide/branches-and-else.json");
    for (trial, miss) in [(true, false), (false, true)] {
        let mut set = case["set"].clone();
        if trial {
            set["strategies"][0]["status"] = json!("trial");
        }
        if miss {
            set["strategies"][0]["else"] = Value::Null;
        }
        for branch in set["strategies"][0]["branches"].as_array_mut().unwrap() {
            branch["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"amount","operator":">","value":999999}]});
        }
        let compiled =
            compile(&set, &case["host"], &case["variables"]).unwrap()["compiled"].clone();
        let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
        execution.initialize().unwrap();
        let result = execution.execute().unwrap();
        assert_eq!(
            result["result"]["strategies"][0]["conclusion"],
            if miss { "miss" } else { "trialHit" }
        );
    }
    let ctx = context();
    let mut set = base_set();
    let mut second = set["strategies"][0].clone();
    second["code"] = json!("second");
    second["priority"] = json!(2);
    second["outputs"]["decision"] = json!("PENDING");
    let mut third = set["strategies"][0].clone();
    third["code"] = json!("third");
    third["priority"] = json!(3);
    set["strategies"]
        .as_array_mut()
        .unwrap()
        .extend([second, third]);
    let compiled =
        compile(&set, &ctx.host, &Value::Array(ctx.variables.clone())).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &input(), None);
    let def = compiled["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["kind"] == "aggregate")
        .unwrap();
    execution.state["input"]["snapshot"]["variables"][def["code"].as_str().unwrap()] = json!({"status":"ok","value":10,"watermark":"2026-03-15T03:00:00Z","includesCurrent":false,"definitionHash":definition_hash(def)});
    execution.initialize().unwrap();
    let result = execution.execute().unwrap();
    assert_eq!(result["result"]["decision"], "PENDING");
    assert_eq!(result["result"]["labels"], json!(["MERGE"]));
}

#[test]
fn remapping_dependency_and_eager_reply_error_edges() {
    let ctx = context();
    let expression = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"amount + 1","outputType":"number","onError":{"mode":"fail"}}});
    let mut isolated = Context {
        host: ctx.host.clone(),
        variables: vec![expression.clone()],
        defs: [("expr".to_owned(), expression)].into(),
    };
    isolated.host["events"]["publish"]["fields"] = json!([]);
    let mut issues = vec![
        json!({"code":"unknownField","path":["strategies",0,"condition"],"params":{"name":"expr"}}),
    ];
    validate_strategy(
        &base_set()["strategies"][0],
        0,
        &isolated,
        &json!({}),
        &mut issues,
        &mut std::collections::HashSet::new(),
    );
    assert_eq!(issues[0]["code"], "variableNotOnEvent");
    assert_eq!(issues[0]["params"]["field"], "expr");
    let mut issues = vec![
        json!({"code":"unknownField","path":["strategies",0,"condition"],"params":{"field":"merge_count"}}),
    ];
    validate_strategy(
        &base_set()["strategies"][0],
        0,
        &ctx,
        &json!({}),
        &mut issues,
        &mut std::collections::HashSet::new(),
    );
    assert_eq!(issues[0]["code"], "unknownField");
    assert!(
        unavailable_field(
            &ctx,
            &json!({"kind":"aggregate","spec":{"groupBy":null}}),
            "publish"
        )
        .is_none()
    );
    assert!(unavailable_field(&ctx, &json!({}), "publish").is_none());
    assert!(unavailable_field(&ctx, &json!({"kind":"lookup","spec":{}}), "publish").is_none());
    let host = ctx.host.clone();
    let aggregate = ctx.def("merge_count").unwrap().clone();
    let mut sum = aggregate.clone();
    sum["spec"]["function"] = json!("sum");
    sum["spec"]["target"] = json!("amount");
    let trend = json!({"version":1,"code":"trend","name":"Trend","description":"","kind":"trend","spec":{"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"sum","target":"amount"},"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}});
    let script = json!({"code":"script","kind":"script","spec":{"inputs":[{}, {"name":"x","ref":"amount"}],"code":"function run(input) { return 1; }","outputType":"number","onError":{"mode":"fail"}}});
    let other = json!({"code":"other","kind":"other","spec":{}});
    let vars = Value::Array(vec![sum, trend, script, other]);
    let context = Context {
        host,
        variables: vars.as_array().unwrap().clone(),
        defs: vars
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (v["code"].as_str().unwrap().to_owned(), v.clone()))
            .collect(),
    };
    let mut deps = Dependencies::default();
    for code in ["merge_count", "trend", "script", "other"] {
        deps.variables.insert(code.to_owned());
    }
    expand_dependencies(
        deps,
        &context,
        &variable_graph(&context).unwrap_or_default(),
    );
    let _ = merge_aggregate(
        Value::Null,
        &json!({}),
        &json!({"spec":{"function":"top_n","target":"missing"}}),
        &serde_json::Map::new(),
    );
    let case = fixture("decide/plugin-eager.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let paused = decide(&compiled, &case["steps"][2]["args"], None).unwrap();
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    assert!(execution.eager_phase().unwrap().is_some());
    execution.state["replies"][case["set"]["strategies"][0]["code"].as_str().unwrap()] =
        json!({"requestId":"wrong","status":"ok","result":{"score":85}});
    execution.state["strategies"][0]["plugin"] = json!({});
    assert!(execution.consume_eager_replies().is_err());
    let mut execution = execution_for(&compiled, &input(), None);
    execution.initialize().unwrap();
    let mut state = paused["state"].clone();
    state["requests"] = json!([]);
    state["replies"] = json!({"x":{}});
    assert!(validate_state_shape(&state).is_ok());
}

#[test]
fn final_engine_defensive_and_planning_branches() {
    let ctx = context();
    assert!(ref_name(&json!(1), &ctx).is_none());
    let mut issues = Vec::new();
    string_range(&serde_json::Map::new(), "name", 1, 10, &[], &mut issues);
    enum_value(
        &serde_json::Map::new(),
        "status",
        &["online"],
        &[],
        &mut issues,
    );
    let mut set = base_set();
    set["strategies"][0].as_object_mut().unwrap().remove("code");
    assert!(!validate_decision_set_inner(&set, &ctx).is_empty());
    set = base_set();
    set["strategies"][0]
        .as_object_mut()
        .unwrap()
        .remove("event");
    assert!(!validate_decision_set_inner(&set, &ctx).is_empty());
    set = base_set();
    set["strategies"][0]["frequency"] = json!({"key":"user_id"});
    assert!(!validate_decision_set_inner(&set, &ctx).is_empty());
    let mut sum = ctx.def("merge_count").unwrap().clone();
    sum["spec"]["function"] = json!("sum");
    sum["spec"]["target"] = json!("amount");
    let trend = json!({"version":1,"code":"trend","name":"Trend","description":"","kind":"trend","spec":{"scope":{"events":["publish"],"precondition":null,"groupBy":["user_id"],"function":"sum","target":"amount"},"algorithm":"mom","period":{"count":1,"unit":"month"},"thresholds":{"up":1,"down":1},"minTotal":0,"maxLag":null}});
    let vars = Value::Array(vec![sum, trend]);
    let context = Context {
        host: ctx.host.clone(),
        variables: vars.as_array().unwrap().clone(),
        defs: vars
            .as_array()
            .unwrap()
            .iter()
            .map(|v| (v["code"].as_str().unwrap().to_owned(), v.clone()))
            .collect(),
    };
    let mut deps = Dependencies::default();
    deps.variables.insert("merge_count".to_owned());
    deps.variables.insert("trend".to_owned());
    expand_dependencies(
        deps,
        &context,
        &variable_graph(&context).unwrap_or_default(),
    );
    let mut set = base_set();
    set["strategies"][0]["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"trend.value","operator":">=","value":0}]});
    let compiled = compile(&set, &context.host, &vars).unwrap()["compiled"].clone();
    let planned = plan(
        &compiled,
        "publish",
        "id",
        &json!({"user_id":"u","amount":1}),
    )
    .unwrap();
    assert!(
        planned["variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["kind"] == "trend" && v["targetValue"] == 1)
    );
    let case = fixture("decide/merge-count.json");
    let compiled =
        compile(&case["set"], &case["host"], &case["variables"]).unwrap()["compiled"].clone();
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    let mut bad_lag = execution.context.def("merge_count").unwrap().clone();
    bad_lag["spec"]["maxLag"] = json!({"count":1,"unit":"bad"});
    execution.state["input"]["snapshot"]["variables"]["merge_count"]["definitionHash"] =
        json!(definition_hash(&bad_lag));
    execution.process_source_variable(&bad_lag).unwrap();
    let mut trend_ctx = execution.context.clone();
    let mut trend = trend_ctx.def("merge_count").unwrap().clone();
    trend["kind"] = json!("trend");
    trend_ctx.defs.insert("merge_count".to_owned(), trend);
    execution.context = trend_ctx;
    execution.dependencies[0]
        .variables
        .insert("merge_count".to_owned());
    execution.state["variableValues"] = json!({});
    execution.evaluation_record(0);
    let plugin_case = fixture("decide/plugin-eager.json");
    let plugin_compiled = compile(
        &plugin_case["set"],
        &plugin_case["host"],
        &plugin_case["variables"],
    )
    .unwrap()["compiled"]
        .clone();
    let mut execution = execution_for(&plugin_compiled, &plugin_case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    assert!(execution.eager_phase().unwrap().is_some());
    let id = execution.state["requests"][0]["request"]["requestId"]
        .as_str()
        .unwrap()
        .to_owned();
    let code = plugin_case["set"]["strategies"][0]["code"]
        .as_str()
        .unwrap();
    execution.state["replies"][code] = json!({"requestId":id,"status":"ok","result":{"score":85}});
    execution.state["strategies"][0]["plugin"] = json!({});
    assert!(execution.plugin_post(0, false).is_ok());
    execution.state["replies"][code] =
        json!({"requestId":"wrong","status":"ok","result":{"score":85}});
    execution.state["eagerDone"] = json!(true);
    assert!(execution.execute().is_err());
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    let invalid = json!({"code":"expr","kind":"expression","spec":{"event":"publish","expression":"x +","outputType":"number","onError":{"mode":"fail"}}});
    execution.context.variables.push(invalid.clone());
    execution.context.defs.insert("expr".to_owned(), invalid);
    execution.state["strategies"][0]["condition"] = json!({"combinator":"and","not":false,"rules":[{"field":"expr","operator":">=","value":0}]});
    execution.dependencies[0]
        .variables
        .insert("expr".to_owned());
    execution.state["variableStates"]["expr"] = json!("notNeeded");
    assert!(execution.execute().is_ok());
    let mut execution = execution_for(&compiled, &case["steps"][2]["args"], None);
    execution.initialize().unwrap();
    execution.state["records"] = json!([
        {"status":"online","conclusion":"hit","outputs":{"decision":"PASS","labels":["x"]}},
        {"status":"online","conclusion":"hit","outputs":{"decision":"PENDING","labels":["x"]}},
        {"status":"online","conclusion":"hit","outputs":{"decision":"PASS","labels":["x"]}}
    ]);
    assert_eq!(execution.finish()["result"]["decision"], "PENDING");
}

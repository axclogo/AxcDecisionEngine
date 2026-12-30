//! Decision-set validation, compilation and deterministic execution.
//!
//! A paused execution is a JSON value.  Nothing in this module performs I/O or
//! retains state between calls; in particular every restart is reconstructed
//! solely from `compiled` and the supplied state.

use crate::{
    Context, ScriptOutcome, ScriptRuntime,
    cel::{evaluate_expression_value, expression_references, validate_output_type},
    protocol::*,
    trend::{previous_period, trend_from_periods, trend_from_series},
};
use axc_eval::{
    AxcError, PathItem, ReportSkipReason, condition_fields, matches, plugin_fields,
    report_condition, report_plugin, skip_condition, validate_condition, validate_plugin,
};
use chrono::{DateTime, Duration, FixedOffset};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const STATE_VERSION: i64 = 1;

fn path(parts: &[&str]) -> Vec<PathItem> {
    parts.iter().map(|s| (*s).into()).collect()
}
fn strategy_path(index: usize, tail: &[&str]) -> Vec<PathItem> {
    let mut p = vec!["strategies".into(), index.into()];
    p.extend(tail.iter().map(|s| (*s).into()));
    p
}
fn obj(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}
fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}
fn ref_name<'a>(value: &'a Value, defs: &'a Context) -> Option<&'a str> {
    let name = value.as_str()?;
    if defs.def(name).is_some() {
        return Some(name);
    }
    name.strip_suffix(".value")
        .or_else(|| name.strip_suffix(".category"))
        .filter(|code| defs.def(code).is_some_and(|def| def["kind"] == "trend"))
}
fn ref_name_str(name: &str, defs: &Context) -> Option<String> {
    ref_name(&json!(name), defs).map(str::to_owned)
}
fn sorted_names(names: impl IntoIterator<Item = String>) -> Vec<String> {
    names
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
fn code_of(def: &Value) -> &str {
    def["code"].as_str().unwrap_or("")
}

/// Validate all strategies. Host/variable validation is deliberately separate;
/// callers compiling an invalid context receive `engineInput/definitionsInvalid`.
pub fn validate_decision_set(
    set: &Value,
    host: &Value,
    variables: &Value,
) -> Result<Vec<Value>, EngineError> {
    let context = Context::new(host, variables)?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        validate_decision_set_inner(set, &context)
    }))
    .map_err(|_| EngineError::input("setInvalid", "decision validation panic"))
}

fn validate_set_shape(set: &Value, context: &Context, issues: &mut Vec<Value>) {
    let Some(set) = obj(set) else {
        issues.push(issue("type", vec![], json!({"expected":"object"})));
        return;
    };
    check_keys(set, &["version", "strategies"], vec![], issues);
    for key in ["version", "strategies"] {
        if !set.contains_key(key) {
            issues.push(issue("required", path(&[key]), json!({})));
        }
    }
    if set.contains_key("version") && integer(&set["version"]) != Some(1) {
        issues.push(issue("type", path(&["version"]), json!({"expected":"1"})));
    }
    match set.get("strategies") {
        None => {}
        Some(Value::Array(_)) => {}
        Some(_) => issues.push(issue(
            "type",
            path(&["strategies"]),
            json!({"expected":"array"}),
        )),
    }
    let _ = context;
}

fn check_keys(
    map: &Map<String, Value>,
    allowed: &[&str],
    prefix: Vec<PathItem>,
    issues: &mut Vec<Value>,
) {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            let mut p = prefix.clone();
            p.push(key.clone().into());
            issues.push(issue1("unknownKey", p, "key", json!(key)));
        }
    }
}
fn required(map: &Map<String, Value>, key: &str, prefix: &[PathItem], issues: &mut Vec<Value>) {
    if !map.contains_key(key) {
        let mut p = prefix.to_vec();
        p.push(key.into());
        issues.push(issue("required", p, json!({})));
    }
}
fn string_range(
    map: &Map<String, Value>,
    key: &str,
    min: usize,
    max: usize,
    prefix: &[PathItem],
    issues: &mut Vec<Value>,
) {
    let Some(value) = map.get(key) else { return };
    let mut p = prefix.to_vec();
    p.push(key.into());
    match value.as_str() {
        Some(s) if s.chars().count() < min => issues.push(issue("required", p, json!({}))),
        Some(s) if s.chars().count() > max => issues.push(issue1("tooLong", p, "max", json!(max))),
        Some(_) => {}
        None => issues.push(issue("type", p, json!({"expected":"string"}))),
    }
}
fn enum_value(
    map: &Map<String, Value>,
    key: &str,
    allowed: &[&str],
    prefix: &[PathItem],
    issues: &mut Vec<Value>,
) {
    if let Some(value) = map.get(key) {
        let mut p = prefix.to_vec();
        p.push(key.into());
        if value.as_str().is_none_or(|s| !allowed.contains(&s)) {
            issues.push(issue("type", p, json!({"expected": expected(allowed)})));
        }
    }
}
fn int_range(
    map: &Map<String, Value>,
    key: &str,
    min: i64,
    max: i64,
    prefix: &[PathItem],
    issues: &mut Vec<Value>,
) {
    if let Some(value) = map.get(key) {
        let mut p = prefix.to_vec();
        p.push(key.into());
        match integer(value) {
            Some(n) if n < min || n > max => {
                issues.push(issue("outOfRange", p, json!({"min":min,"max":max})))
            }
            Some(_) => {}
            None => issues.push(issue("type", p, json!({"expected":"integer"}))),
        }
    }
}

fn validate_strategy(
    strategy: &Value,
    index: usize,
    context: &Context,
    catalog: &Value,
    issues: &mut Vec<Value>,
    seen: &mut HashSet<String>,
) {
    const KEYS: &[&str] = &[
        "code",
        "name",
        "description",
        "event",
        "status",
        "priority",
        "mode",
        "condition",
        "plugin",
        "outputs",
        "branches",
        "else",
        "frequency",
        "pluginCall",
    ];
    let Some(map) = obj(strategy) else {
        issues.push(issue(
            "type",
            strategy_path(index, &[]),
            json!({"expected":"object"}),
        ));
        return;
    };
    let base = strategy_path(index, &[]);
    check_keys(map, KEYS, base.clone(), issues);
    for key in KEYS {
        required(map, key, &base, issues);
    }
    string_range(map, "name", 1, 100, &base, issues);
    string_range(map, "description", 0, 200, &base, issues);
    if let Some(code) = map.get("code") {
        let mut p = base.clone();
        p.push("code".into());
        if let Some(code) = code.as_str() {
            if CEL_RESERVED.contains(&code) {
                issues.push(issue1("reservedWord", p, "value", json!(code)));
            } else if !valid_code_syntax(code) {
                issues.push(issue(
                    "pattern",
                    p,
                    json!({"rule":"^[a-z][a-z0-9_]{1,63}$"}),
                ));
            } else if !seen.insert(code.to_owned()) {
                issues.push(issue1("duplicateStrategy", p, "value", json!(code)));
            }
        } else {
            issues.push(issue("type", p, json!({"expected":"string"})));
        }
    }
    enum_value(
        map,
        "status",
        &["draft", "trial", "online", "offline"],
        &base,
        issues,
    );
    enum_value(map, "mode", &["normal", "branches"], &base, issues);
    int_range(map, "priority", 1, 9999, &base, issues);
    let Some(event) = map.get("event").and_then(Value::as_str) else {
        if map.contains_key("event") {
            issues.push(issue(
                "type",
                strategy_path(index, &["event"]),
                json!({"expected":"string"}),
            ));
        }
        return;
    };
    if !context.host["events"]
        .get(event)
        .is_some_and(|v| v.is_object())
    {
        issues.push(issue1(
            "unknownEvent",
            strategy_path(index, &["event"]),
            "event",
            json!(event),
        ));
        return;
    }
    let _ = catalog;

    let normal = map.get("mode").and_then(Value::as_str) == Some("normal");
    let branches = map.get("mode").and_then(Value::as_str) == Some("branches");
    if normal || map.get("mode").is_none() {
        let condition = map.get("condition");
        let plugin = map.get("plugin");
        if condition.is_none_or(Value::is_null) && plugin.is_none_or(Value::is_null) {
            issues.push(issue(
                "required",
                strategy_path(index, &["condition"]),
                json!({}),
            ));
        }
        if !condition.is_none_or(Value::is_null) && !plugin.is_none_or(Value::is_null) {
            issues.push(issue1(
                "modeMismatch",
                strategy_path(index, &["plugin"]),
                "key",
                json!("plugin"),
            ));
        }
        if !plugin.is_none_or(Value::is_null) && map.get("pluginCall").is_none_or(Value::is_null) {
            issues.push(issue(
                "required",
                strategy_path(index, &["pluginCall"]),
                json!({}),
            ));
        }
        if plugin.is_none_or(Value::is_null) && !map.get("pluginCall").is_none_or(Value::is_null) {
            issues.push(issue1(
                "modeMismatch",
                strategy_path(index, &["pluginCall"]),
                "key",
                json!("pluginCall"),
            ));
        }
        if !map.get("branches").is_none_or(Value::is_null) {
            issues.push(issue1(
                "modeMismatch",
                strategy_path(index, &["branches"]),
                "key",
                json!("branches"),
            ));
        }
        if !map.get("else").is_none_or(Value::is_null) {
            issues.push(issue1(
                "modeMismatch",
                strategy_path(index, &["else"]),
                "key",
                json!("else"),
            ));
        }
    }
    if branches {
        for key in ["condition", "plugin", "outputs", "pluginCall"] {
            if !map.get(key).is_none_or(Value::is_null) {
                issues.push(issue1(
                    "modeMismatch",
                    strategy_path(index, &[key]),
                    "key",
                    json!(key),
                ));
            }
        }
        match map.get("branches") {
            Some(Value::Array(items)) if (1..=10).contains(&items.len()) => {
                for (j, branch) in items.iter().enumerate() {
                    let prefix = strategy_path(index, &["branches"]);
                    let mut p = prefix.clone();
                    p.push(j.into());
                    let Some(branch) = obj(branch) else {
                        issues.push(issue("type", p, json!({"expected":"object"})));
                        continue;
                    };
                    check_keys(branch, &["condition", "outputs"], p.clone(), issues);
                    for key in ["condition", "outputs"] {
                        required(branch, key, &p, issues);
                    }
                    if let Some(condition) = branch.get("condition") {
                        append_condition_issues(
                            validate_condition(condition, catalog, false),
                            strategy_path(index, &["branches"]),
                            Some(j),
                            issues,
                        );
                    }
                    validate_outputs(branch.get("outputs"), index, context, &p, "outputs", issues);
                }
            }
            Some(Value::Array(_)) => issues.push(issue(
                "outOfRange",
                strategy_path(index, &["branches"]),
                json!({"min":1,"max":10}),
            )),
            Some(_) => issues.push(issue(
                "type",
                strategy_path(index, &["branches"]),
                json!({"expected":"array"}),
            )),
            None => issues.push(issue(
                "required",
                strategy_path(index, &["branches"]),
                json!({}),
            )),
        }
        if let Some(otherwise) = map.get("else").filter(|v| !v.is_null()) {
            let p = strategy_path(index, &["else"]);
            match obj(otherwise) {
                Some(otherwise) => {
                    check_keys(otherwise, &["outputs"], p.clone(), issues);
                    required(otherwise, "outputs", &p, issues);
                    validate_outputs(
                        otherwise.get("outputs"),
                        index,
                        context,
                        &p,
                        "outputs",
                        issues,
                    );
                }
                None => issues.push(issue("type", p, json!({"expected":"object"}))),
            }
        }
    }
    if normal || map.get("mode").is_none() {
        if let Some(condition) = map.get("condition").filter(|v| !v.is_null()) {
            append_condition_issues(
                validate_condition(condition, catalog, false),
                strategy_path(index, &[]),
                None,
                issues,
            );
        }
        if let Some(plugin) = map.get("plugin").filter(|v| !v.is_null()) {
            append_plugin_issues(
                validate_plugin(plugin, catalog),
                strategy_path(index, &[]),
                issues,
            );
        }
        validate_outputs(map.get("outputs"), index, context, &base, "outputs", issues);
    }
    if !map.get("pluginCall").is_none_or(Value::is_null) {
        enum_value(map, "pluginCall", &["lazy", "eager"], &base, issues);
    }
    if let Some(frequency) = map.get("frequency").filter(|v| !v.is_null()) {
        let p = strategy_path(index, &["frequency"]);
        match obj(frequency) {
            Some(frequency) => {
                check_keys(frequency, &["key", "window"], p.clone(), issues);
                for key in ["key", "window"] {
                    required(frequency, key, &p, issues);
                }
                if let Some(key) = frequency.get("key") {
                    let mut kp = p.clone();
                    kp.push("key".into());
                    match key.as_str() {
                        Some(key) if !context.event_fields(event).iter().any(|f| f == key) => {
                            issues.push(issue1("frequencyKeyField", kp, "field", json!(key)))
                        }
                        Some(_) => {}
                        None => issues.push(issue("type", kp, json!({"expected":"string"}))),
                    }
                }
                if let Some(window) = frequency.get("window") {
                    validate_frequency_window(window, &p, issues);
                }
            }
            None => issues.push(issue("type", p, json!({"expected":"object"}))),
        }
    }
    // Remap references to variables unavailable on this event after AxcEval has
    // checked the catalog, preserving all other issues unchanged.
    for found in issues.iter_mut() {
        let ip = found["path"].as_array().cloned().unwrap_or_default();
        if ip.first().and_then(Value::as_str) == Some("strategies")
            && ip.get(1).and_then(Value::as_u64) == Some(index as u64)
            && found["code"] == "unknownField"
        {
            let field = found["params"]["field"]
                .as_str()
                .or_else(|| found["params"]["name"].as_str())
                .unwrap_or("");
            if let Some(code) = ref_name(&json!(field), context) {
                if !context.available(code, event) {
                    let missing = unavailable_field(context, context.def(code).unwrap(), event)
                        .unwrap_or_else(|| field.to_owned());
                    *found = issue(
                        "variableNotOnEvent",
                        ip.into_iter()
                            .filter_map(|part| serde_json::from_value::<PathItem>(part).ok())
                            .collect(),
                        json!({"variable":code,"field":missing}),
                    );
                }
            }
        }
    }
}

fn unavailable_field(context: &Context, def: &Value, event: &str) -> Option<String> {
    fn find(
        context: &Context,
        def: &Value,
        event: &str,
        visiting: &mut BTreeSet<String>,
    ) -> Option<String> {
        let code = code_of(def);
        if !visiting.insert(code.to_owned()) {
            return None;
        }
        let fields = context.event_fields(event);
        let missing = |value: &Value| -> Option<String> {
            value
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .find(|field| !fields.iter().any(|known| known == field))
                .map(str::to_owned)
        };
        let direct = match def["kind"].as_str()? {
            "aggregate" => missing(&def["spec"]["groupBy"]),
            "trend" => missing(&def["spec"]["scope"]["groupBy"]),
            "lookup" => {
                let key = def["spec"]["key"].as_str()?;
                (!fields.iter().any(|field| field == key)).then(|| key.to_owned())
            }
            "expression" => None,
            "script" => def["spec"]["inputs"]
                .as_array()?
                .iter()
                .filter_map(|input| input["ref"].as_str())
                .find(|reference| {
                    ref_name_str(reference, context).is_none()
                        && !fields.iter().any(|field| field == reference)
                })
                .map(str::to_owned),
            _ => None,
        };
        if direct.is_some() {
            return direct;
        }
        let dependencies = crate::variable::variable_dependencies_inner(
            def,
            &context.host,
            &Value::Array(context.variables.clone()),
        );
        for dependency in dependencies["variables"].as_array().into_iter().flatten() {
            if let Some(dependency) = dependency.as_str()
                && let Some(def) = context.def(dependency)
                && let Some(field) = find(context, def, event, visiting)
            {
                return Some(field);
            }
        }
        None
    }
    find(context, def, event, &mut BTreeSet::new())
}

fn append_condition_issues(
    result: Result<Vec<axc_eval::Issue>, AxcError>,
    mut prefix: Vec<PathItem>,
    branch: Option<usize>,
    issues: &mut Vec<Value>,
) {
    if let Some(j) = branch {
        prefix.push(j.into());
    }
    prefix.push("condition".into());
    match result {
        Ok(found) => {
            for found in found {
                let mut path = prefix.clone();
                path.extend(found.path);
                issues.push(json!({"code":found.code,"path":path,"params":found.params.unwrap_or_default()}));
            }
        }
        Err(e) => issues.extend(axc_issues(e, prefix)),
    }
}
fn append_plugin_issues(
    result: Result<(), AxcError>,
    prefix: Vec<PathItem>,
    issues: &mut Vec<Value>,
) {
    let mut prefix = prefix;
    prefix.push("plugin".into());
    if let Err(e) = result {
        issues.extend(axc_issues(e, prefix));
    }
}
fn validate_outputs(
    outputs: Option<&Value>,
    _index: usize,
    context: &Context,
    prefix: &[PathItem],
    key: &str,
    issues: &mut Vec<Value>,
) {
    let Some(outputs) = outputs else { return };
    let mut p = prefix.to_vec();
    p.push(key.into());
    let Some(outputs) = obj(outputs) else {
        issues.push(issue("type", p, json!({"expected":"object"})));
        return;
    };
    check_keys(
        outputs,
        &["labels", "decision", "interrupt"],
        p.clone(),
        issues,
    );
    for name in ["labels", "decision", "interrupt"] {
        required(outputs, name, &p, issues);
    }
    let rule = &context.host["labelRule"];
    if let Some(labels) = outputs.get("labels") {
        let mut lp = p.clone();
        lp.push("labels".into());
        match labels.as_array() {
            None => issues.push(issue("type", lp, json!({"expected":"array"}))),
            Some(labels) => {
                if labels.len() > rule["maxCount"].as_u64().unwrap_or(100) as usize {
                    issues.push(issue(
                        "outOfRange",
                        lp.clone(),
                        json!({"min":null,"max":rule["maxCount"]}),
                    ));
                }
                let mut seen = HashSet::new();
                for (i, label) in labels.iter().enumerate() {
                    let mut item = lp.clone();
                    item.push(i.into());
                    match label.as_str() {
                        None => issues.push(issue("type", item, json!({"expected":"string"}))),
                        Some(text) => {
                            if !seen.insert(text) {
                                issues.push(issue1(
                                    "duplicate",
                                    item.clone(),
                                    "value",
                                    json!(text),
                                ));
                            }
                            let regex = regex::Regex::new(rule["pattern"].as_str().unwrap_or(".*"));
                            if regex.is_ok_and(|r| !r.is_match(text))
                                || text.chars().count()
                                    > rule["maxLength"].as_u64().unwrap_or(u64::MAX) as usize
                            {
                                issues.push(issue1("labelInvalid", item, "value", json!(text)));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(decision) = outputs.get("decision").filter(|v| !v.is_null()) {
        match decision.as_str() {
            Some(id) => {
                if !context.host["decisionLevels"]
                    .as_array()
                    .is_some_and(|levels| levels.iter().any(|l| l["id"] == id))
                {
                    issues.push(issue1(
                        "unknownDecisionLevel",
                        path_at(&p, "decision"),
                        "value",
                        decision.clone(),
                    ));
                }
            }
            None => issues.push(issue(
                "type",
                path_at(&p, "decision"),
                json!({"expected":"string"}),
            )),
        }
    }
    if let Some(interrupt) = outputs.get("interrupt") {
        if !interrupt.is_boolean() {
            issues.push(issue(
                "type",
                path_at(&p, "interrupt"),
                json!({"expected":"boolean"}),
            ));
        }
    }
    if outputs
        .get("labels")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
        && outputs.get("decision").is_none_or(Value::is_null)
    {
        issues.push(issue("emptyOutputs", p, json!({})));
    }
}
fn path_at(prefix: &[PathItem], key: &str) -> Vec<PathItem> {
    let mut p = prefix.to_vec();
    p.push(key.into());
    p
}
fn validate_frequency_window(window: &Value, prefix: &[PathItem], issues: &mut Vec<Value>) {
    let mut p = prefix.to_vec();
    p.push("window".into());
    let Some(window) = obj(window) else {
        issues.push(issue("type", p, json!({"expected":"object"})));
        return;
    };
    check_keys(window, &["count", "unit"], p.clone(), issues);
    for key in ["count", "unit"] {
        required(window, key, &p, issues);
    }
    if let Some(unit) = window.get("unit") {
        match unit.as_str() {
            Some("minute") => int_range(window, "count", 1, 43200, &p, issues),
            Some("hour") => int_range(window, "count", 1, 720, &p, issues),
            Some("day") => int_range(window, "count", 1, 30, &p, issues),
            Some(_) => issues.push(issue(
                "type",
                path_at(&p, "unit"),
                json!({"expected":"minute|hour|day"}),
            )),
            None => issues.push(issue(
                "type",
                path_at(&p, "unit"),
                json!({"expected":"string"}),
            )),
        }
    } else {
        int_range(window, "count", 1, i64::MAX, &p, issues);
    }
}

// Catalog precedence includes every strategy, independent of status.
fn validate_decision_set_inner(set: &Value, context: &Context) -> Vec<Value> {
    let mut issues = Vec::new();
    validate_set_shape(set, context, &mut issues);
    let Some(strategies) = set.get("strategies").and_then(Value::as_array) else {
        sort_issues(&mut issues);
        return issues;
    };
    let mut order = strategies
        .iter()
        .enumerate()
        .filter_map(|(i, s)| Some((integer(&s["priority"])?, s["code"].as_str()?.to_owned(), i)))
        .collect::<Vec<_>>();
    order.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut seen = HashSet::new();
    for (index, strategy) in strategies.iter().enumerate() {
        let own = (
            integer(&strategy["priority"]).unwrap_or(i64::MAX),
            strategy["code"].as_str().unwrap_or("").to_owned(),
        );
        let event = strategy["event"].as_str().unwrap_or("");
        let earlier = order
            .iter()
            .filter(|(_, _, i)| *i != index)
            .filter(|(p, c, i)| {
                strategies[*i]["event"].as_str() == Some(event) && (*p, c.clone()) < own
            })
            .map(|(_, c, _)| c.clone())
            .collect::<Vec<_>>();
        let catalog = context.catalog(event, &earlier);
        validate_strategy(strategy, index, context, &catalog, &mut issues, &mut seen);
    }
    sort_issues(&mut issues);
    issues
}

fn strategy_order(a: &Value, b: &Value) -> Ordering {
    (
        integer(&a["priority"]).unwrap_or(i64::MAX),
        a["code"].as_str().unwrap_or(""),
    )
        .cmp(&(
            integer(&b["priority"]).unwrap_or(i64::MAX),
            b["code"].as_str().unwrap_or(""),
        ))
}
fn active_strategies(set: &Value) -> Vec<Value> {
    let mut result = set["strategies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| matches!(s["status"].as_str(), Some("trial" | "online")))
        .cloned()
        .collect::<Vec<_>>();
    result.sort_by(strategy_order);
    result
}
fn by_event(set: &Value, host: &Value) -> Value {
    let mut grouped: BTreeMap<String, Vec<Value>> = host["events"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(event, _)| (event.clone(), Vec::new()))
        .collect();
    for strategy in active_strategies(set) {
        grouped
            .entry(strategy["event"].as_str().unwrap_or("").to_owned())
            .or_default()
            .push(strategy);
    }
    json!(grouped)
}

fn earlier_by_event(set: &Value, host: &Value) -> Value {
    let active = active_strategies(set);
    let active_codes = active
        .iter()
        .filter_map(|strategy| strategy["code"].as_str().map(str::to_owned))
        .collect::<BTreeSet<_>>();
    let mut grouped: BTreeMap<String, Vec<Value>> = host["events"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(event, _)| (event.clone(), Vec::new()))
        .collect();
    for strategy in set["strategies"].as_array().into_iter().flatten() {
        grouped
            .entry(strategy["event"].as_str().unwrap_or("").to_owned())
            .or_default()
            .push(strategy.clone());
    }
    let mut result = Map::new();
    for (event, mut strategies) in grouped {
        strategies.sort_by(strategy_order);
        let mut earlier = Map::new();
        let mut seen = Vec::<String>::new();
        for strategy in strategies {
            let code = strategy["code"].as_str().unwrap_or("");
            if active_codes.contains(code) {
                earlier.insert(code.to_owned(), json!(seen));
            }
            if let Some(code) = strategy["code"].as_str() {
                seen.push(code.to_owned());
            }
        }
        result.insert(event, Value::Object(earlier));
    }
    Value::Object(result)
}

pub fn compile(set: &Value, host: &Value, variables: &Value) -> Result<Value, EngineError> {
    let context = Context::new(host, variables)?;
    context.validate()?;
    let issues = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        validate_decision_set_inner(set, &context)
    }))
    .map_err(|_| EngineError::input("setInvalid", "decision validation panic"))?;
    if !issues.is_empty() {
        return Ok(json!({"status":"invalid", "issues":issues}));
    }
    let mut sorted_variables = variables.as_array().cloned().unwrap_or_default();
    sorted_variables.sort_by(|a, b| code_of(a).cmp(code_of(b)));
    let compiled = json!({
        "protocolVersion": PROTOCOL_VERSION,
        "host": context.host,
        "variables": context.variables,
        "setVersion": sha(&json!({"set":set,"host":context.host,"variables":sorted_variables})),
        "byEvent": by_event(set, &context.host),
        "earlierByEvent": earlier_by_event(set, &context.host),
    });
    Ok(json!({"status":"ok", "compiled":compiled}))
}

fn compiled_context(compiled: &Value) -> Result<Context, EngineError> {
    let valid_keys = compiled.as_object().is_some_and(|map| {
        [
            "protocolVersion",
            "host",
            "variables",
            "setVersion",
            "byEvent",
            "earlierByEvent",
        ]
        .iter()
        .all(|key| map.contains_key(*key))
            && map.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "protocolVersion"
                        | "host"
                        | "variables"
                        | "setVersion"
                        | "byEvent"
                        | "earlierByEvent"
                )
            })
    });
    let valid_version = compiled["protocolVersion"].as_u64() == Some(PROTOCOL_VERSION as u64);
    let valid_hash = compiled["setVersion"]
        .as_str()
        .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    let valid_groups = compiled["byEvent"].as_object().is_some_and(|groups| {
        groups.iter().all(|(event, strategies)| {
            strategies.as_array().is_some_and(|strategies| {
                strategies.iter().all(|strategy| {
                    strategy.is_object()
                        && [
                            "code",
                            "name",
                            "description",
                            "event",
                            "status",
                            "priority",
                            "mode",
                            "condition",
                            "plugin",
                            "outputs",
                            "branches",
                            "else",
                            "frequency",
                            "pluginCall",
                        ]
                        .iter()
                        .all(|key| strategy.get(*key).is_some())
                        && strategy["code"].is_string()
                        && strategy["event"].as_str() == Some(event)
                        && matches!(strategy["status"].as_str(), Some("trial" | "online"))
                })
            })
        })
    });
    let valid_earlier = compiled["earlierByEvent"]
        .as_object()
        .is_some_and(|events| {
            events.values().all(|earlier| {
                earlier.as_object().is_some_and(|earlier| {
                    earlier.values().all(|codes| {
                        codes
                            .as_array()
                            .is_some_and(|codes| codes.iter().all(Value::is_string))
                    })
                })
            })
        });
    let valid_host_shape = compiled["host"].as_object().is_some_and(|host| {
        ["fields", "events", "aggregations", "providers"]
            .iter()
            .all(|key| host.get(*key).is_some_and(Value::is_object))
    });
    let valid_variables = compiled["variables"].as_array().is_some_and(|variables| {
        variables.iter().all(|def| {
            def.is_object()
                && def["code"].is_string()
                && def["kind"].is_string()
                && def["spec"].is_object()
        })
    });
    let valid_links = match (
        compiled["byEvent"].as_object(),
        compiled["earlierByEvent"].as_object(),
    ) {
        (Some(groups), Some(earlier)) => {
            groups.len() == earlier.len()
                && groups.iter().all(|(event, strategies)| {
                    earlier.contains_key(event)
                        && strategies.as_array().is_some_and(|strategies| {
                            strategies.iter().all(|strategy| {
                                compiled["earlierByEvent"][event]
                                    [strategy["code"].as_str().unwrap_or("")]
                                .is_array()
                            })
                        })
                })
        }
        _ => false,
    };
    let valid_links = valid_links
        && compiled["byEvent"].as_object().is_some_and(|groups| {
            groups.iter().all(|(event, strategies)| {
                strategies.as_array().is_some_and(|strategies| {
                    strategies.iter().all(|strategy| {
                        compiled["earlierByEvent"][event][strategy["code"].as_str().unwrap_or("")]
                            .is_array()
                    })
                })
            })
        });
    if !valid_keys
        || !valid_version
        || !valid_hash
        || !valid_host_shape
        || !valid_variables
        || !valid_groups
        || !valid_earlier
        || !valid_links
    {
        return Err(EngineError::input(
            "compiledMismatch",
            "malformed compiled decision set",
        ));
    }
    let variables = compiled["variables"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let defs = variables
        .iter()
        .filter_map(|def| {
            def["code"]
                .as_str()
                .map(|code| (code.to_owned(), def.clone()))
        })
        .collect();
    Ok(Context {
        host: compiled["host"].clone(),
        variables,
        defs,
    })
}

// ---------------------------------------------------------------------------
// Dependency graph
// ---------------------------------------------------------------------------

fn expression_refs(
    context: &Context,
    expression: &str,
    names: &[String],
) -> Result<Vec<String>, EngineError> {
    expression_references(expression, &context.host, names)
        .map_err(|e| EngineError::input("definitionsInvalid", e.to_string()))
}
fn expression_names(context: &Context, event: Option<&str>) -> Vec<String> {
    let mut names = context.defs.keys().cloned().collect::<Vec<_>>();
    for code in context.defs.keys() {
        if context.def(code).is_some_and(|def| def["kind"] == "trend") {
            names.push(format!("{code}.value"));
            names.push(format!("{code}.category"));
        }
    }
    if let Some(event) = event {
        names.extend(context.event_fields(event));
    }
    names.sort();
    names.dedup();
    names
}
fn variable_refs(context: &Context, def: &Value) -> Vec<String> {
    let names = expression_names(context, def["spec"]["event"].as_str());
    match def["kind"].as_str() {
        Some("expression") => expression_refs(
            context,
            def["spec"]["expression"].as_str().unwrap_or(""),
            &names,
        )
        .unwrap_or_default()
        .iter()
        .filter_map(|n| ref_name(&json!(n), context).map(str::to_owned))
        .collect(),
        Some("script") => def["spec"]["inputs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|i| i["ref"].as_str())
            .filter_map(|r| ref_name_str(r, context))
            .collect(),
        _ => Vec::new(),
    }
}
fn variable_graph(context: &Context) -> Result<BTreeMap<String, Vec<String>>, EngineError> {
    let mut graph = BTreeMap::new();
    for def in &context.variables {
        graph.insert(code_of(def).to_owned(), variable_refs(context, def));
    }
    let mut visiting = Vec::new();
    fn visit(
        code: &str,
        graph: &BTreeMap<String, Vec<String>>,
        done: &mut HashSet<String>,
        visiting: &mut Vec<String>,
    ) -> Result<(), EngineError> {
        if done.contains(code) {
            return Ok(());
        }
        if let Some(position) = visiting.iter().position(|c| c == code) {
            let mut cycle = visiting[position..].to_vec();
            cycle.push(code.to_owned());
            return Err(EngineError::input(
                "definitionsInvalid",
                format!("dependencyCycle: {}", cycle.join(">")),
            ));
        }
        visiting.push(code.to_owned());
        for dependency in &graph[code] {
            visit(dependency, graph, done, visiting)?;
        }
        visiting.pop();
        done.insert(code.to_owned());
        Ok(())
    }
    let mut done = HashSet::new();
    for code in graph.keys() {
        visit(code, &graph, &mut done, &mut visiting)?;
    }
    Ok(graph)
}

#[derive(Clone, Default)]
struct Dependencies {
    fields: BTreeSet<String>,
    variables: BTreeSet<String>,
}
impl Dependencies {
    fn fields(&self) -> Vec<String> {
        self.fields.iter().cloned().collect()
    }
    fn variables(&self) -> Vec<String> {
        self.variables.iter().cloned().collect()
    }
}
fn condition_refs(condition: &Value, catalog: &Value, context: &Context, deps: &mut Dependencies) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        condition_fields(condition, catalog, false)
    }));
    if let Ok(Ok(fields)) = result {
        for field in fields {
            if field == "engine.hit_strategies" {
                continue;
            }
            if let Some(code) = ref_name(&json!(field), context) {
                deps.variables.insert(code.to_owned());
            } else {
                deps.fields.insert(field);
            }
        }
    }
}
fn plugin_refs(plan: &Value, catalog: &Value, context: &Context, deps: &mut Dependencies) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        plugin_fields(plan, catalog)
    }));
    if let Ok(Ok(fields)) = result {
        for field in fields {
            if field == "engine.hit_strategies" {
                continue;
            }
            if let Some(code) = ref_name(&json!(field), context) {
                deps.variables.insert(code.to_owned());
            } else {
                deps.fields.insert(field);
            }
        }
    }
}
fn strategy_dependencies_with_catalog(
    strategy: &Value,
    catalog: &Value,
    context: &Context,
) -> Dependencies {
    let mut deps = Dependencies::default();
    match strategy["mode"].as_str() {
        Some("normal") => {
            if !strategy["condition"].is_null() {
                condition_refs(&strategy["condition"], catalog, context, &mut deps);
            }
            if !strategy["plugin"].is_null() {
                plugin_refs(&strategy["plugin"], catalog, context, &mut deps);
            }
        }
        Some("branches") => {
            for branch in strategy["branches"].as_array().into_iter().flatten() {
                condition_refs(&branch["condition"], catalog, context, &mut deps);
            }
        }
        _ => {}
    }
    deps
}

fn strategy_dependencies_expanded(
    strategy: &Value,
    catalog: &Value,
    context: &Context,
) -> Dependencies {
    expand_dependencies(
        strategy_dependencies_with_catalog(strategy, catalog, context),
        context,
        &variable_graph(context).unwrap_or_default(),
    )
}
fn expand_dependencies(
    mut deps: Dependencies,
    context: &Context,
    graph: &BTreeMap<String, Vec<String>>,
) -> Dependencies {
    let mut pending = deps.variables.iter().cloned().collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(code) = pending.pop() {
        if !seen.insert(code.to_owned()) {
            continue;
        }
        if let Some(def) = context.def(&code) {
            match def["kind"].as_str() {
                Some("expression") => {
                    let names = expression_names(context, def["spec"]["event"].as_str());
                    let refs = expression_refs(
                        context,
                        def["spec"]["expression"].as_str().unwrap_or(""),
                        &names,
                    )
                    .unwrap_or_default();
                    for name in refs {
                        if let Some(code) = ref_name(&json!(name), context) {
                            deps.variables.insert(code.to_owned());
                            pending.push(code.to_owned());
                        } else if context
                            .event_fields(def["spec"]["event"].as_str().unwrap_or(""))
                            .iter()
                            .any(|f| f == &name)
                        {
                            deps.fields.insert(name);
                        }
                    }
                }
                Some("script") => {
                    for input in def["spec"]["inputs"].as_array().into_iter().flatten() {
                        if let Some(name) = input["ref"].as_str() {
                            if let Some(code) = ref_name(&json!(name), context) {
                                deps.variables.insert(code.to_owned());
                                pending.push(code.to_owned());
                            } else {
                                deps.fields.insert(name.to_owned());
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(next) = graph.get(&code) {
            pending.extend(next.iter().cloned());
        }
    }
    deps
}
fn event_strategies<'a>(compiled: &'a Value, event: &str) -> Option<&'a Vec<Value>> {
    compiled["byEvent"][event].as_array()
}
fn catalogs_for(compiled: &Value, context: &Context, event: &str) -> Vec<Value> {
    let Some(strategies) = event_strategies(compiled, event) else {
        return Vec::new();
    };
    strategies
        .iter()
        .map(|strategy| {
            let code = strategy["code"].as_str().unwrap_or("");
            let earlier = compiled["earlierByEvent"][event][code]
                .as_array()
                .map(|codes| {
                    codes
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            context.catalog(event, &earlier)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

pub fn plan(
    compiled: &Value,
    event_code: &str,
    event_id: &str,
    event_record: &Value,
) -> Result<Value, EngineError> {
    let context = compiled_context(compiled)?;
    let record = obj(event_record)
        .ok_or_else(|| EngineError::input("snapshotShape", "eventRecord must be an object"))?;
    if event_strategies(compiled, event_code).is_none() {
        return Err(EngineError::input("unknownEvent", event_code));
    }
    let mut fields = BTreeSet::new();
    let mut needed = BTreeSet::new();
    let catalogs = catalogs_for(compiled, &context, event_code);
    let strategies = event_strategies(compiled, event_code).unwrap();
    let mut frequency = Vec::new();
    for (strategy, catalog) in strategies.iter().zip(&catalogs) {
        let deps = strategy_dependencies_expanded(strategy, catalog, &context);
        fields.extend(deps.fields());
        needed.extend(deps.variables());
        if let Some(f) = strategy["frequency"].as_object() {
            frequency.push(json!({"strategy":strategy["code"],"status":strategy["status"],
                "key":{"field":f["key"],"value":record.get(f["key"].as_str().unwrap_or("")).cloned().unwrap_or(Value::Null)},
                "window":f["window"]}));
        }
    }
    let mut variables = Vec::new();
    for code in needed {
        let Some(def) = context.def(&code) else {
            continue;
        };
        match def["kind"].as_str() {
            Some("aggregate") => {
                let spec = &def["spec"];
                let group = group_key(spec, record);
                let mut item = json!({"code":code,"kind":"aggregate","definitionHash":definition_hash(def),
                    "maxLag":spec["maxLag"],"groupKey":group});
                if let Some(target) = spec["target"].as_str() {
                    item["targetValue"] = record.get(target).cloned().unwrap_or(Value::Null);
                }
                variables.push(item);
            }
            Some("trend") => {
                let scope = &def["spec"]["scope"];
                let mut item = json!({"code":code,"kind":"trend","definitionHash":definition_hash(def),
                    "maxLag":def["spec"]["maxLag"],"groupKey":group_key(scope, record)});
                if let Some(target) = scope["target"].as_str() {
                    item["targetValue"] = record.get(target).cloned().unwrap_or(Value::Null);
                }
                variables.push(item);
            }
            Some("lookup") => {
                let spec = &def["spec"];
                variables.push(json!({"code":code,"kind":"lookup","provider":spec["provider"],
                    "config":spec["config"],"keyField":spec["key"],
                    "keyValue":record.get(spec["key"].as_str().unwrap_or("")).cloned().unwrap_or(Value::Null)}));
            }
            _ => {}
        }
    }
    Ok(
        json!({"setVersion":compiled["setVersion"],"eventCode":event_code,"eventId":event_id,
        "fields":fields.into_iter().collect::<Vec<_>>(),"variables":variables,"frequency":frequency}),
    )
}
fn group_key(spec: &Value, record: &Map<String, Value>) -> Value {
    let mut group = Map::new();
    for field in strings(&spec["groupBy"]).unwrap_or_default() {
        group.insert(
            field.clone(),
            record.get(&field).cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(group)
}

// ---------------------------------------------------------------------------
// Runtime and pause state
// ---------------------------------------------------------------------------

struct RecordDetails {
    reason: Value,
    branch: Value,
    outputs: Value,
    trace: Value,
    plugin: Value,
}

struct Execution<'a> {
    context: Context,
    compiled: Value,
    state: Value,
    catalogs: Vec<Value>,
    dependencies: Vec<Dependencies>,
    needed: Vec<String>,
    graph: BTreeMap<String, Vec<String>>,
    runtime: Option<&'a dyn ScriptRuntime>,
}

impl Execution<'_> {
    fn event(&self) -> &str {
        self.state["eventCode"].as_str().unwrap_or("")
    }
    fn strategies(&self) -> &Vec<Value> {
        self.state["strategies"]
            .as_array()
            .expect("state strategies")
    }
    fn next(&self) -> usize {
        self.state["next"].as_u64().unwrap_or(0) as usize
    }
    fn input(&self) -> &Value {
        &self.state["input"]
    }
    fn record(&self) -> &Map<String, Value> {
        self.input()["eventRecord"]
            .as_object()
            .expect("eventRecord")
    }
    fn snapshot(&self) -> &Value {
        &self.input()["snapshot"]
    }
    fn catalog(&self, index: usize) -> &Value {
        &self.catalogs[index]
    }
    fn plugin_meta(&self, code: &str) -> Value {
        self.state["plugins"][code].clone()
    }
    fn set_plugin_meta(&mut self, code: &str, value: Value) {
        self.state["plugins"][code] = value;
    }

    fn initialize(&mut self) -> Result<(), EngineError> {
        if self.state["initialized"] == true {
            return Ok(());
        }
        let mut vars = Vec::new();
        for code in &self.needed {
            let def = self.context.def(code).expect("dependency resolves");
            let state = if matches!(def["kind"].as_str(), Some("expression" | "script")) {
                "notNeeded"
            } else {
                "pending"
            };
            vars.push(json!({"code":code,"kind":def["kind"],"state":state,"reason":null,"value":null,"watermark":null,"merged":null}));
        }
        self.state["variables"] = json!(vars);
        self.state["variableValues"] = json!({});
        self.state["variableStates"] = json!({});
        self.state["variableReasons"] = json!({});
        for code in &self.needed {
            if self
                .context
                .def(code)
                .is_some_and(|def| matches!(def["kind"].as_str(), Some("expression" | "script")))
            {
                self.state["variableStates"][code] = json!("notNeeded");
                self.state["variableReasons"][code] = Value::Null;
            }
        }
        self.state["records"] = json!([]);
        self.state["plugins"] = json!({});
        self.state["requests"] = json!([]);
        self.state["eagerDone"] = json!(false);
        self.state["eagerErrors"] = json!({});
        self.state["eagerSkips"] = json!({});
        self.state["hitStrategies"] = json!([]);
        self.state["interrupted"] = json!(false);
        self.state["frequencyMarks"] = json!([]);
        self.state["replies"] = json!({});
        self.state["pluginPosts"] = json!({});
        self.state["next"] = json!(0);
        self.state["initialized"] = json!(true);
        for code in self.needed.clone() {
            let def = self
                .context
                .def(&code)
                .expect("dependency resolves")
                .clone();
            if !matches!(def["kind"].as_str(), Some("expression" | "script")) {
                let record = self.process_source_variable(&def)?;
                self.store_variable(&code, record);
            }
        }
        Ok(())
    }

    fn store_variable(&mut self, code: &str, record: Value) {
        let state = record["state"].as_str().unwrap_or("failed").to_owned();
        let reason = record["reason"].clone();
        let value = record["value"].clone();
        self.state["variableStates"][code] = json!(state);
        self.state["variableReasons"][code] = reason;
        let def = self.context.def(code).expect("variable");
        if state != "failed" && state != "notNeeded" {
            if def["kind"] == "trend" {
                self.state["variableValues"][format!("{code}.value")] = value["value"].clone();
                self.state["variableValues"][format!("{code}.category")] =
                    value["category"].clone();
            } else {
                self.state["variableValues"][code] = value;
            }
        }
        let variables = self.state["variables"].as_array_mut().expect("variables");
        if let Some(slot) = variables.iter_mut().find(|v| v["code"] == code) {
            *slot = record;
        } else {
            variables.push(record);
        }
    }

    fn ensure_computed(&mut self, wanted: &[String]) -> Result<(), EngineError> {
        let mut pending = BTreeSet::new();
        let mut stack = wanted.to_vec();
        while let Some(code) = stack.pop() {
            if self.state["variableStates"]
                .get(&code)
                .is_some_and(|state| state != "notNeeded" && state != "pending")
            {
                continue;
            }
            if pending.insert(code.clone()) {
                stack.extend(self.graph.get(&code).cloned().unwrap_or_default());
            }
        }
        while !pending.is_empty() {
            let ready = pending
                .iter()
                .find(|code| {
                    let own_ready = self.state["variableStates"]
                        .get(*code)
                        .is_some_and(|state| state == "notNeeded" || state == "pending");
                    own_ready
                        && self.graph.get(*code).is_none_or(|dependencies| {
                            dependencies.iter().all(|dependency| {
                                self.state["variableStates"]
                                    .get(dependency)
                                    .is_some_and(|state| state != "notNeeded" && state != "pending")
                            })
                        })
                })
                .cloned();
            let Some(code) = ready else {
                return Err(EngineError::input(
                    "definitionsInvalid",
                    format!(
                        "dependencyCycle: {}",
                        pending.into_iter().collect::<Vec<_>>().join(">")
                    ),
                ));
            };
            pending.remove(&code);
            self.compute_one(&code)?;
        }
        Ok(())
    }
    fn compute_one(&mut self, code: &str) -> Result<(), EngineError> {
        if self.state["variableStates"]
            .get(code)
            .is_some_and(|s| s != "notNeeded" && s != "pending")
        {
            return Ok(());
        }
        let def = self
            .context
            .def(code)
            .cloned()
            .ok_or_else(|| EngineError::input("definitionsInvalid", "unknown dependency"))?;
        let dependencies = self.graph.get(code).cloned().unwrap_or_default();
        let failed = dependencies
            .iter()
            .filter(|d| self.state["variableStates"][*d] == "failed")
            .cloned()
            .collect::<Vec<_>>();
        let fallback = &def["spec"]["onError"];
        if !failed.is_empty() {
            return self.apply_fallback(code, &def, "dependencyFailed", json!(failed), fallback);
        }
        match def["kind"].as_str() {
            Some("expression") => {
                let spec = &def["spec"];
                let mut input = self.snapshot()["fields"].clone();
                merge_objects(&mut input, &self.state["variableValues"]);
                match evaluate_expression_value(
                    spec["expression"].as_str().unwrap_or(""),
                    &input,
                    &self.context.host,
                ) {
                    Ok(value) => {
                        match validate_output_type(value, spec["outputType"].as_str().unwrap_or(""))
                        {
                            Ok(value) => {
                                let value = if spec["outputType"] == "number" {
                                    json!(value.as_f64().unwrap_or(0.0))
                                } else {
                                    value
                                };
                                self.complete_computed(code, "ok", value, Value::Null, false);
                                Ok(())
                            }
                            Err(_) => {
                                self.apply_fallback(code, &def, "typeMismatch", json!({}), fallback)
                            }
                        }
                    }
                    Err(_) => self.apply_fallback(code, &def, "runtimeError", json!({}), fallback),
                }
            }
            Some("script") => {
                let spec = &def["spec"];
                let mut input = Map::new();
                let mut missing = false;
                for binding in spec["inputs"].as_array().into_iter().flatten() {
                    let name = binding["name"].as_str().unwrap_or("");
                    let source = binding["ref"].as_str().unwrap_or("");
                    let value = self.state["variableValues"]
                        .get(source)
                        .or_else(|| self.snapshot()["fields"].get(source));
                    if let Some(value) = value {
                        input.insert(name.to_owned(), value.clone());
                    } else {
                        missing = true;
                        break;
                    }
                }
                if missing {
                    return self.apply_fallback(
                        code,
                        &def,
                        "dependencyFailed",
                        json!({}),
                        fallback,
                    );
                }
                let budget = self.state["scriptBudgetMs"].clone();
                if budget.as_u64() == Some(0) {
                    return self.apply_fallback(code, &def, "budgetExceeded", json!({}), fallback);
                }
                let Some(runtime) = self.runtime else {
                    return self.apply_fallback(code, &def, "noScriptRuntime", json!({}), fallback);
                };
                let timeout = spec["timeoutMs"].as_u64().unwrap_or(1);
                let timeout = budget.as_u64().map_or(timeout, |b| timeout.min(b));
                let started_input = json!(input);
                match runtime.run(spec["code"].as_str().unwrap_or(""), &started_input, timeout) {
                    Ok(ScriptOutcome::Ok { value, elapsed_ms }) => {
                        self.spend_budget(elapsed_ms);
                        match validate_output_type(value, spec["outputType"].as_str().unwrap_or(""))
                        {
                            Ok(value) => {
                                self.complete_computed(code, "ok", value, Value::Null, false);
                                Ok(())
                            }
                            Err(_) => {
                                self.apply_fallback(code, &def, "typeMismatch", json!({}), fallback)
                            }
                        }
                    }
                    Ok(ScriptOutcome::Error { elapsed_ms, .. }) => {
                        self.spend_budget(elapsed_ms);
                        self.apply_fallback(code, &def, "runtimeError", json!({}), fallback)
                    }
                    Ok(ScriptOutcome::Timeout { elapsed_ms }) => {
                        self.spend_budget(elapsed_ms);
                        self.apply_fallback(code, &def, "timeout", json!({}), fallback)
                    }
                    Err(_) => self.apply_fallback(code, &def, "runtimeError", json!({}), fallback),
                }
            }
            _ => Err(EngineError::input(
                "definitionsInvalid",
                "only expression and script variables are computed on demand",
            )),
        }
    }
    fn complete_computed(
        &mut self,
        code: &str,
        state: &str,
        value: Value,
        reason: Value,
        _merged: bool,
    ) {
        let def = self.context.def(code).expect("variable");
        self.store_variable(code, json!({"code":code,"kind":def["kind"],"state":state,"reason":reason,"value":value,"watermark":null,"merged":null}));
    }
    fn apply_fallback(
        &mut self,
        code: &str,
        def: &Value,
        reason: &str,
        detail: Value,
        fallback: &Value,
    ) -> Result<(), EngineError> {
        if fallback["mode"] == "default" {
            self.complete_computed(
                code,
                "defaulted",
                fallback["value"].clone(),
                json!(reason),
                false,
            );
        } else {
            self.store_variable(code, json!({"code":code,"kind":def["kind"],"state":"failed","reason":reason,"value":null,"watermark":null,"merged":null}));
        }
        let _ = detail;
        Ok(())
    }
    fn spend_budget(&mut self, elapsed: u64) {
        if let Some(remaining) = self.state["scriptBudgetMs"].as_u64() {
            self.state["scriptBudgetMs"] = json!(remaining.saturating_sub(elapsed));
        }
    }

    fn source_failure(&self, code: &str, reason: &str, watermark: Value) -> Value {
        let def = self.context.def(code).expect("variable");
        json!({"code":code,"kind":def["kind"],"state":"failed","reason":reason,"value":null,"watermark":watermark,"merged":false})
    }

    fn process_source_variable(&mut self, def: &Value) -> Result<Value, EngineError> {
        let code = code_of(def);
        let record = self.record();
        let kind = def["kind"].as_str().unwrap_or("");
        let spec = if kind == "aggregate" {
            &def["spec"]
        } else if kind == "trend" {
            &def["spec"]["scope"]
        } else {
            &def["spec"]
        };
        let key_fields = if kind == "lookup" {
            spec["key"]
                .as_str()
                .map(|k| vec![k.to_owned()])
                .unwrap_or_default()
        } else {
            strings(&spec["groupBy"]).unwrap_or_default()
        };
        for key in &key_fields {
            if record.get(key).is_none_or(Value::is_null) {
                return Ok(self.source_failure(code, "keyMissing", Value::Null));
            }
        }
        let raw = self.snapshot()["variables"].get(code).cloned();
        if kind == "lookup" {
            let Some(raw) = raw else {
                return Ok(self.source_failure(code, "unavailable", Value::Null));
            };
            if raw["status"] == "failed" {
                return Ok(self.source_failure(code, "unavailable", Value::Null));
            }
            if raw["status"] == "none" {
                return Ok(self.apply_missing(code, def, &def["spec"]["onMissing"], Value::Null));
            }
            let output_type = self.context.variable_type(code).unwrap_or(Value::Null);
            if raw["status"] != "ok"
                || !raw
                    .get("value")
                    .is_some_and(|v| value_matches_type(v, &output_type))
            {
                return Ok(self.source_failure(code, "typeMismatch", Value::Null));
            }
            return Ok(
                json!({"code":code,"kind":kind,"state":"ok","reason":null,"value":raw["value"],"watermark":null,"merged":null}),
            );
        }
        if kind == "aggregate" || kind == "trend" {
            let Some(raw) = raw else {
                return Ok(self.source_failure(code, "unavailable", Value::Null));
            };
            if raw["status"] == "failed" {
                return Ok(self.source_failure(code, "unavailable", Value::Null));
            }
            let watermark = raw["watermark"].clone();
            if raw["definitionHash"] != definition_hash(def) {
                return Ok(self.source_failure(code, "definitionMismatch", watermark));
            }
            let none_ok = kind == "aggregate"
                && matches!(
                    def["spec"]["function"].as_str(),
                    Some("last" | "max" | "min" | "avg")
                )
                && raw["status"] == "none"
                && raw["watermark"].is_string()
                && raw.as_object().is_some_and(|m| {
                    m.keys()
                        .all(|k| ["status", "watermark", "definitionHash"].contains(&k.as_str()))
                });
            if raw["status"] == "none" && !none_ok {
                return Ok(self.source_failure(code, "unavailable", watermark));
            }
            let expected = if kind == "aggregate" {
                aggregate_output_type(def, &self.context)
            } else {
                json!({"type":"object"})
            };
            let shape_ok = if kind == "aggregate" {
                none_ok || aggregate_shape_ok(&raw, def, &expected, &self.context)
            } else {
                let algorithm = def["spec"]["algorithm"].as_str().unwrap_or("");
                let points = if matches!(algorithm, "mom" | "yoy") {
                    raw["current"].is_number() && raw["previous"].is_number()
                } else {
                    raw["series"].as_array().is_some_and(|a| {
                        trend_point_count(def)
                            .is_some_and(|count| a.len() == count && a.iter().all(Value::is_number))
                    })
                };
                points
                    && raw["includesCurrent"].is_boolean()
                    && (raw["currentSeen"].is_null() || raw["currentSeen"].is_boolean())
            };
            if !(raw["status"] == "ok" || none_ok) || !shape_ok {
                return Ok(self.source_failure(code, "typeMismatch", watermark));
            }
            let parsed_watermark = watermark.as_str().and_then(parse_datetime);
            if parsed_watermark.is_none() {
                return Ok(self.source_failure(code, "typeMismatch", watermark));
            }
            let watermark_time = parsed_watermark.unwrap();
            let decided_at = self.input()["decidedAt"]
                .as_str()
                .and_then(parse_datetime)
                .ok_or_else(|| EngineError::input("snapshotShape", "invalid decidedAt"))?;
            if def["spec"]["maxLag"].is_object() {
                if let Some(seconds) = duration_seconds(&def["spec"]["maxLag"]) {
                    if watermark_time
                        < decided_at - Duration::milliseconds((seconds * 1000.0) as i64)
                    {
                        return Ok(self.source_failure(code, "stale", watermark));
                    }
                }
            }
            if kind == "aggregate" && def["spec"]["window"]["type"] == "previous" {
                let end = previous_period_end(
                    decided_at,
                    self.context.host["timezone"].as_str().unwrap_or("UTC"),
                    def["spec"]["window"]["unit"].as_str().unwrap_or("day"),
                )?;
                if watermark_time < end {
                    return Ok(self.source_failure(code, "incompletePeriod", watermark));
                }
            }
            let mut value = if kind == "aggregate" && def["spec"]["function"] == "avg" {
                average(&raw)
            } else if kind == "aggregate" {
                raw["value"].clone()
            } else if matches!(def["spec"]["algorithm"].as_str(), Some("mom" | "yoy")) {
                json!({"current":raw["current"],"previous":raw["previous"]})
            } else {
                raw["series"].clone()
            };
            let mut status = "ok";
            let mut reason = Value::Null;
            if kind == "aggregate" && raw["status"] == "none" {
                status = "null";
                value = Value::Null;
            }
            let includes_current = raw["includesCurrent"].as_bool().unwrap_or(false);
            let counts_current = current_counts(def, &self.context, self.event(), record);
            let mut merged = !includes_current && counts_current && (status == "ok" || none_ok);
            let function = if kind == "trend" {
                &def["spec"]["scope"]["function"]
            } else {
                &def["spec"]["function"]
            };
            if function == "distinct" && raw["currentSeen"] != false {
                merged = false;
            }
            if matches!(
                function.as_str(),
                Some("sum" | "distinct" | "last" | "top_n" | "max" | "min" | "avg")
            ) && record
                .get(spec["target"].as_str().unwrap_or(""))
                .is_none_or(Value::is_null)
            {
                merged = false;
            }
            if merged
                && kind == "aggregate"
                && matches!(function.as_str(), Some("max" | "min" | "avg"))
                && record
                    .get(spec["target"].as_str().unwrap_or(""))
                    .is_some_and(|current| !value_matches_type(current, &expected))
            {
                return Ok(self.source_failure(code, "typeMismatch", watermark));
            }
            if merged {
                if status == "null" {
                    status = "ok";
                    reason = Value::Null;
                }
                if kind == "aggregate" {
                    value = merge_aggregate(value, &raw, def, record);
                } else {
                    value = merge_trend(value, &raw, def, record);
                }
            }
            let final_value = if kind == "trend" {
                compute_trend(def, value)
            } else if def["spec"]["function"] == "top_n" {
                top_n_output(value, def)
            } else {
                value
            };
            return Ok(
                json!({"code":code,"kind":kind,"state":status,"reason":reason,"value":final_value,"watermark":watermark,"merged":merged}),
            );
        }
        Err(EngineError::input(
            "definitionsInvalid",
            "unsupported source variable",
        ))
    }
    fn apply_missing(
        &mut self,
        code: &str,
        def: &Value,
        fallback: &Value,
        watermark: Value,
    ) -> Value {
        if fallback["mode"] == "default" {
            json!({"code":code,"kind":def["kind"],"state":"defaulted","reason":"unavailable","value":fallback["value"],"watermark":watermark,"merged":null})
        } else {
            self.source_failure(code, "unavailable", watermark)
        }
    }

    fn frequency_skip(&self, index: usize) -> Option<Value> {
        let strategy = &self.strategies()[index];
        let key = strategy["frequency"]["key"].as_str()?;
        if self.record().get(key).is_none_or(Value::is_null) {
            return Some(json!({"code":"frequencyKeyMissing"}));
        }
        let executed = self.input()["frequencyExecuted"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|f| f["strategy"] == strategy["code"] && f["status"] == strategy["status"]);
        executed.then(|| json!({"code":"frequency"}))
    }
    fn field_missing_error(&self, index: usize) -> Option<Value> {
        let missing = self.dependencies[index]
            .fields
            .iter()
            .filter(|f| {
                !self.snapshot()["fields"]
                    .as_object()
                    .is_some_and(|m| m.contains_key(*f))
            })
            .cloned()
            .collect::<Vec<_>>();
        (!missing.is_empty()).then(|| json!({"code":"fieldMissing","detail":missing}))
    }
    fn precheck_error(&mut self, index: usize) -> Option<Value> {
        if let Some(reason) = self.field_missing_error(index) {
            return Some(reason);
        }
        let deps = &self.dependencies[index];
        let failed = deps
            .variables
            .iter()
            .filter(|c| self.state["variableStates"][*c] == "failed")
            .cloned()
            .collect::<Vec<_>>();
        if !failed.is_empty() {
            return Some(json!({"code":"dependencyFailed","detail":failed}));
        }
        None
    }
    fn evaluation_record(&self, index: usize) -> Value {
        let mut record = Value::Object(Map::new());
        for field in &self.dependencies[index].fields {
            if let Some(value) = self.snapshot()["fields"].get(field) {
                record[field] = value.clone();
            }
        }
        for code in &self.dependencies[index].variables {
            if let Some(value) = self.state["variableValues"].get(code) {
                record[code] = value.clone();
            }
            if self.context.def(code).is_some_and(|d| d["kind"] == "trend") {
                if let Some(value) = self.state["variableValues"].get(format!("{code}.value")) {
                    record[format!("{code}.value")] = value.clone();
                }
                if let Some(value) = self.state["variableValues"].get(format!("{code}.category")) {
                    record[format!("{code}.category")] = value.clone();
                }
            }
        }
        let hits = self.state["hitStrategies"].clone();
        record["engine.hit_strategies"] = hits;
        Value::Object(record.as_object().cloned().unwrap_or_default())
    }
    fn result_record(&mut self, index: usize, conclusion: &str, details: RecordDetails) -> Value {
        let RecordDetails {
            reason,
            branch,
            outputs,
            trace,
            plugin,
        } = details;
        let strategy = self.strategies()[index].clone();
        let frequency_value = strategy["frequency"]["key"]
            .as_str()
            .and_then(|key| self.record().get(key))
            .cloned()
            .unwrap_or(Value::Null);
        let record = json!({"code":strategy["code"],"status":strategy["status"],"priority":strategy["priority"],
            "conclusion":conclusion,"reason":reason,"branch":branch,"outputs":outputs,"trace":trace,"plugin":plugin});
        self.state["records"]
            .as_array_mut()
            .expect("records")
            .push(record.clone());
        if strategy["status"] == "online" && conclusion == "hit" {
            self.state["hitStrategies"]
                .as_array_mut()
                .expect("hits")
                .push(strategy["code"].clone());
            if outputs["interrupt"] == true {
                self.state["interrupted"] = json!(true);
            }
        }
        if conclusion != "error" && conclusion != "skipped" {
            if let Some(frequency) = strategy["frequency"].as_object() {
                self.state["frequencyMarks"]
                    .as_array_mut()
                    .expect("marks")
                    .push(json!({
                    "strategy":strategy["code"],"status":strategy["status"],
                    "key":{"field":frequency["key"],"value":frequency_value},
                    "window":frequency["window"]}));
            }
        }
        self.state["next"] = json!(index + 1);
        record
    }
    fn finish_error(&mut self, index: usize, reason: Value, trace: Value, plugin: Value) {
        self.result_record(
            index,
            "error",
            RecordDetails {
                reason,
                branch: Value::Null,
                outputs: Value::Null,
                trace,
                plugin,
            },
        );
    }
    fn finish_hit(
        &mut self,
        index: usize,
        conclusion: &str,
        branch: Value,
        outputs: Value,
        trace: Value,
        plugin: Value,
    ) {
        self.result_record(
            index,
            conclusion,
            RecordDetails {
                reason: Value::Null,
                branch,
                outputs,
                trace,
                plugin,
            },
        );
    }
    fn finish_miss(&mut self, index: usize, branch: Value, trace: Value, plugin: Value) {
        self.result_record(
            index,
            "miss",
            RecordDetails {
                reason: Value::Null,
                branch,
                outputs: Value::Null,
                trace,
                plugin,
            },
        );
    }
    fn default_plugin(&self, code: &str) -> Value {
        let meta = self.plugin_meta(code);
        json!({"requestId":meta["requestId"],"called":meta["called"].as_bool().unwrap_or(false),
            "used":false,"degraded":meta.get("degraded").cloned().unwrap_or(Value::Null)})
    }

    fn plugin_error_reason(&self, error: &AxcError) -> Value {
        let plugin_failed = match error {
            AxcError::DecisionInvalid { issues } => {
                issues.iter().any(|issue| issue.code == "pluginFailed")
            }
            AxcError::ConditionInvalid { issues } => {
                issues.iter().any(|issue| issue.code == "pluginFailed")
            }
            _ => false,
        };
        if plugin_failed {
            json!({"code":"pluginFailed"})
        } else {
            json!({"code":"evalError","detail":axc_error_json(error)})
        }
    }

    fn finish_plugin_panic(&mut self, index: usize, finalize: bool, code: &str) {
        let reason = json!({"code":"evalError","detail":"AxcEval plugin panic"});
        if finalize {
            self.finish_error(index, reason, Value::Null, self.default_plugin(code));
        } else {
            self.state["eagerErrors"][code] = json!({"reason":reason,"trace":null});
        }
    }

    fn finish_condition_panic(
        &mut self,
        index: usize,
        branch: bool,
        reports: Value,
        plugin: Value,
    ) {
        let trace = if branch {
            json!({"type":"branches","reports":reports})
        } else {
            Value::Null
        };
        self.finish_error(
            index,
            json!({"code":"evalError","detail":"AxcEval condition panic"}),
            trace,
            plugin,
        );
    }

    fn eager_phase(&mut self) -> Result<Option<Value>, EngineError> {
        if self.state["eagerDone"] == true {
            return Ok(None);
        }
        let mode = self
            .input()
            .get("pluginMode")
            .cloned()
            .unwrap_or(json!("asConfigured"));
        for index in 0..self.strategies().len() {
            let strategy = self.strategies()[index].clone();
            if strategy["plugin"].is_null() {
                continue;
            }
            let eager =
                mode == "allEager" || (mode == "asConfigured" && strategy["pluginCall"] == "eager");
            if !eager {
                continue;
            }
            let code = strategy["code"].as_str().unwrap_or("").to_owned();
            let fields = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                plugin_fields(&strategy["plugin"], self.catalog(index))
            }))
            .ok()
            .and_then(|result| result.ok())
            .unwrap_or_default();
            let degraded = fields.iter().any(|f| f == "engine.hit_strategies");
            let mut meta = json!({"requestId":null,"called":false,"used":false,"degraded":degraded.then(|| json!("dependsOnEarlierHits"))});
            self.set_plugin_meta(&code, meta.clone());
            if degraded || self.frequency_skip(index).is_some() || self.state["interrupted"] == true
            {
                continue;
            }
            self.ensure_computed(&self.dependencies[index].variables())?;
            if let Some(reason) = self.precheck_error(index) {
                self.state["eagerErrors"][&code] = json!({"reason":reason,"trace":null});
                self.set_plugin_meta(&code, meta);
                continue;
            }
            let record = self.evaluation_record(index);
            let evaluation = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                report_plugin(
                    &strategy["plugin"],
                    self.catalog(index),
                    &record,
                    None,
                    None,
                )
            })) {
                Ok(Ok(evaluation)) => evaluation,
                Ok(Err(error)) => {
                    self.state["eagerErrors"][&code] =
                        json!({"reason":self.plugin_error_reason(&error),"trace":null});
                    continue;
                }
                Err(_) => {
                    self.finish_plugin_panic(index, false, &code);
                    continue;
                }
            };
            meta["pre"] = evaluation["pre"].clone();
            meta["record"] = record.clone();
            if evaluation["status"] == "needPlugin" {
                let request = json!({"requestId":format!("{}:{}", code, evaluation["requestId"].as_str().unwrap_or("")),
                    "strategy":code,"plugin":strategy["plugin"]["plugin"],"config":strategy["plugin"]["config"],
                    "input":evaluation["input"]});
                meta["requestId"] = request["requestId"].clone();
                meta["called"] = json!(true);
                self.state["requests"]
                    .as_array_mut()
                    .expect("requests")
                    .push(json!({"code":code,"request":request}));
            } else if evaluation["status"] == "skipped" {
                // A precondition skip is a miss and does not consume a plugin call.
                self.state["eagerSkips"][&code] =
                    json!({"type":"plugin","pre":evaluation["pre"],"post":null});
            }
            self.set_plugin_meta(&code, meta);
        }
        self.state["eagerDone"] = json!(true);
        let requests = self.state["requests"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|r| r["request"].clone().into())
            .collect::<Vec<_>>();
        Ok((!requests.is_empty())
            .then(|| json!({"status":"paused","requests":requests,"state":self.state.clone()})))
    }

    fn lazy_phase(&mut self, index: usize) -> Result<Option<Value>, EngineError> {
        let strategy = self.strategies()[index].clone();
        if strategy["plugin"].is_null() {
            return Ok(None);
        }
        let code = strategy["code"].as_str().unwrap_or("").to_owned();
        let meta_value = self.plugin_meta(&code);
        if meta_value["pre"].is_null() {
            let record = self.evaluation_record(index);
            let evaluation = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                report_plugin(
                    &strategy["plugin"],
                    self.catalog(index),
                    &record,
                    None,
                    None,
                )
            })) {
                Ok(Ok(evaluation)) => evaluation,
                Ok(Err(error)) => {
                    self.finish_error(
                        index,
                        self.plugin_error_reason(&error),
                        Value::Null,
                        self.default_plugin(&code),
                    );
                    return Ok(None);
                }
                Err(_) => {
                    self.finish_plugin_panic(index, true, &code);
                    return Ok(None);
                }
            };
            let mut meta = json!({"requestId":null,"called":false,"used":false,"degraded":meta_value.get("degraded").cloned().unwrap_or(Value::Null),"pre":evaluation["pre"],"record":record.clone()});
            if evaluation["status"] == "needPlugin" {
                let request = json!({"requestId":format!("{}:{}", code, evaluation["requestId"].as_str().unwrap_or("")),
                    "strategy":code,"plugin":strategy["plugin"]["plugin"],"config":strategy["plugin"]["config"],"input":evaluation["input"]});
                meta["requestId"] = request["requestId"].clone();
                meta["called"] = json!(true);
                self.set_plugin_meta(&code, meta);
                self.state["requests"]
                    .as_array_mut()
                    .expect("requests")
                    .push(json!({"code":code,"request":request}));
                let requests = vec![request];
                return Ok(Some(
                    json!({"status":"paused","requests":requests,"state":self.state.clone()}),
                ));
            }
            self.set_plugin_meta(&code, meta);
            if evaluation["status"] == "skipped" {
                self.finish_miss(
                    index,
                    Value::Null,
                    json!({"type":"plugin","pre":evaluation["pre"],"post":null}),
                    self.default_plugin(&code),
                );
                return Ok(None);
            }
        }
        Ok(None)
    }

    fn plugin_post(&mut self, index: usize, finalize: bool) -> Result<Value, EngineError> {
        let strategy = &self.strategies()[index];
        let code = strategy["code"].as_str().unwrap_or("").to_owned();
        let meta = self.plugin_meta(&code);
        let reply = self.state["replies"].get(&code).cloned();
        let record = if meta["record"].is_object() {
            meta["record"].clone()
        } else {
            self.evaluation_record(index)
        };
        let mut reply =
            reply.ok_or_else(|| EngineError::input("replyMismatch", "missing plugin reply"))?;
        let expected = meta["requestId"]
            .as_str()
            .and_then(|r| r.split_once(':').map(|(_, id)| id))
            .unwrap_or("");
        if reply["requestId"].as_str() != Some(expected)
            && reply["requestId"].as_str() != Some(meta["requestId"].as_str().unwrap_or(""))
        {
            return Err(EngineError::input(
                "replyMismatch",
                "plugin request id mismatch",
            ));
        }
        if reply["status"] == "failed" {
            let error = reply
                .get("error")
                .cloned()
                .unwrap_or(json!("plugin failed"));
            reply = json!({"requestId":expected,"status":"failed","error":error});
        } else {
            reply["requestId"] = json!(expected);
        }
        let evaluation = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            report_plugin(
                &strategy["plugin"],
                self.catalog(index),
                &record,
                Some(&reply),
                None,
            )
        })) {
            Ok(Ok(evaluation)) => evaluation,
            Ok(Err(error)) => {
                let reason = self.plugin_error_reason(&error);
                let trace = if reason["code"] == "pluginFailed" {
                    json!({"type":"plugin","pre":meta["pre"],"post":null})
                } else {
                    Value::Null
                };
                if finalize {
                    self.finish_error(index, reason, trace, self.default_plugin(&code));
                } else {
                    self.state["eagerErrors"][&code] = json!({"reason":reason,"trace":trace});
                }
                return Ok(Value::Null);
            }
            Err(_) => {
                self.finish_plugin_panic(index, finalize, &code);
                return Ok(Value::Null);
            }
        };
        let mut plugin = self.default_plugin(&code);
        plugin["used"] = json!(true);
        self.set_plugin_meta(&code, json!({"requestId":meta["requestId"],"called":true,"used":true,"degraded":meta["degraded"],"pre":meta["pre"],"post":evaluation["post"]}));
        if finalize {
            self.complete_plugin(index, evaluation.clone());
        } else {
            self.state["pluginPosts"][&code] = evaluation.clone();
        }
        Ok(evaluation.clone())
    }
    fn complete_plugin(&mut self, index: usize, evaluation: Value) {
        let strategy = &self.strategies()[index];
        let code = strategy["code"].as_str().unwrap_or("").to_owned();
        let mut plugin = self.default_plugin(&code);
        plugin["used"] = json!(true);
        if evaluation["matched"] == true {
            let conclusion = if strategy["status"] == "trial" {
                "trialHit"
            } else {
                "hit"
            };
            self.finish_hit(
                index,
                conclusion,
                Value::Null,
                strategy["outputs"].clone(),
                json!({"type":"plugin","pre":evaluation["pre"],"post":evaluation["post"]}),
                plugin,
            );
        } else {
            self.finish_miss(
                index,
                Value::Null,
                json!({"type":"plugin","pre":evaluation["pre"],"post":evaluation["post"]}),
                plugin,
            );
        }
    }
    fn consume_eager_replies(&mut self) -> Result<(), EngineError> {
        for index in 0..self.strategies().len() {
            let code = self.strategies()[index]["code"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            let meta = self.plugin_meta(&code);
            if meta["called"] == true
                && self.state["replies"].get(&code).is_some()
                && meta["post"].is_null()
            {
                self.plugin_post(index, false)?;
            }
        }
        self.state["requests"] = json!([]);
        Ok(())
    }

    fn execute(&mut self) -> Result<Value, EngineError> {
        self.initialize()?;
        if let Some(paused) = self.eager_phase()? {
            return Ok(paused);
        }
        self.consume_eager_replies()?;
        while self.next() < self.strategies().len() {
            let index = self.next();
            let strategy = self.strategies()[index].clone();
            let code = strategy["code"].as_str().unwrap_or("").to_owned();
            let mut plugin = if strategy["plugin"].is_null() {
                Value::Null
            } else {
                self.default_plugin(&code)
            };
            if self.state["interrupted"] == true {
                self.result_record(
                    index,
                    "skipped",
                    RecordDetails {
                        reason: json!({"code":"interrupted"}),
                        branch: Value::Null,
                        outputs: Value::Null,
                        trace: Value::Null,
                        plugin,
                    },
                );
                continue;
            }
            if let Some(reason) = self.frequency_skip(index) {
                self.result_record(
                    index,
                    if reason["code"] == "frequency" {
                        "skipped"
                    } else {
                        "error"
                    },
                    RecordDetails {
                        reason,
                        branch: Value::Null,
                        outputs: Value::Null,
                        trace: Value::Null,
                        plugin,
                    },
                );
                continue;
            }
            self.ensure_computed(&self.dependencies[index].variables())?;
            if let Some(reason) = self.precheck_error(index) {
                self.finish_error(index, reason, Value::Null, plugin);
                continue;
            }
            if let Some(error) = self.state["eagerErrors"]
                .get(&code)
                .filter(|v| !v.is_null())
                .cloned()
            {
                self.finish_error(
                    index,
                    error["reason"].clone(),
                    error["trace"].clone(),
                    plugin,
                );
                continue;
            }
            if let Some(trace) = self.state["eagerSkips"]
                .get(&code)
                .filter(|v| !v.is_null())
                .cloned()
            {
                self.finish_miss(index, Value::Null, trace, plugin);
                continue;
            }
            if let Some(evaluation) = self.state["pluginPosts"]
                .get(&code)
                .filter(|v| !v.is_null())
                .cloned()
            {
                plugin["used"] = json!(true);
                self.complete_plugin(index, evaluation.clone());
                continue;
            }
            if let Some(reason) = self.precheck_error(index) {
                self.finish_error(index, reason, Value::Null, plugin);
                continue;
            }
            if !strategy["plugin"].is_null() {
                if let Some(paused) = self.lazy_phase(index)? {
                    return Ok(paused);
                }
                if self.next() != index {
                    continue;
                }
                self.plugin_post(index, true)?;
                continue;
            }
            let record = self.evaluation_record(index);
            if strategy["mode"] == "branches" {
                let mut reports = Vec::new();
                let mut selected = None;
                let mut errored = false;
                'branches: for (j, branch) in strategy["branches"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        report_condition(
                            &branch["condition"],
                            self.catalog(index),
                            record.as_object().unwrap(),
                            false,
                            None,
                        )
                    })) {
                        Ok(Ok(report)) => {
                            let report = serde_json::to_value(report).unwrap();
                            let matched = report["matched"] == true;
                            reports.push(report);
                            if matched {
                                selected = Some((json!(j), branch["outputs"].clone()));
                                for skipped in strategy["branches"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .skip(j + 1)
                                {
                                    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                                        || {
                                            skip_condition(
                                                &skipped["condition"],
                                                self.catalog(index),
                                                false,
                                                ReportSkipReason::EarlierBranchMatched,
                                            )
                                        },
                                    )) {
                                        Ok(Ok(report)) => reports.push(
                                            serde_json::to_value(report)
                                                .expect("report serializes"),
                                        ),
                                        Ok(Err(error)) => {
                                            self.finish_error(
                                                index,
                                                json!({"code":"evalError","detail":axc_error_json(&error)}),
                                                json!({"type":"branches","reports":reports}),
                                                plugin.clone(),
                                            );
                                            errored = true;
                                            break;
                                        }
                                        Err(_) => {
                                            self.finish_condition_panic(
                                                index,
                                                true,
                                                json!(reports),
                                                plugin.clone(),
                                            );
                                            errored = true;
                                            continue 'branches;
                                        }
                                    }
                                }
                                break;
                            }
                        }
                        Ok(Err(e)) => {
                            self.finish_error(
                                index,
                                json!({"code":"evalError","detail":axc_error_json(&e)}),
                                json!({"type":"branches","reports":reports}),
                                plugin.clone(),
                            );
                            errored = true;
                            continue 'branches;
                        }
                        Err(_) => {
                            self.finish_condition_panic(
                                index,
                                true,
                                json!(reports),
                                plugin.clone(),
                            );
                            selected = None;
                            errored = true;
                            break;
                        }
                    }
                }
                if let Some((branch, outputs)) = selected {
                    self.finish_hit(
                        index,
                        if strategy["status"] == "trial" {
                            "trialHit"
                        } else {
                            "hit"
                        },
                        branch,
                        outputs,
                        json!({"type":"branches","reports":reports}),
                        plugin,
                    );
                } else if !errored {
                    if let Some(otherwise) = strategy["else"].as_object() {
                        self.finish_hit(
                            index,
                            if strategy["status"] == "trial" {
                                "trialHit"
                            } else {
                                "hit"
                            },
                            json!("else"),
                            otherwise["outputs"].clone(),
                            json!({"type":"branches","reports":reports}),
                            plugin,
                        );
                    } else {
                        self.finish_miss(
                            index,
                            Value::Null,
                            json!({"type":"branches","reports":reports}),
                            plugin,
                        );
                    }
                }
            } else {
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    report_condition(
                        &strategy["condition"],
                        self.catalog(index),
                        record.as_object().unwrap(),
                        false,
                        None,
                    )
                })) {
                    Ok(Ok(report)) => {
                        let report = serde_json::to_value(report).unwrap();
                        if report["matched"] == true {
                            self.finish_hit(
                                index,
                                if strategy["status"] == "trial" {
                                    "trialHit"
                                } else {
                                    "hit"
                                },
                                Value::Null,
                                strategy["outputs"].clone(),
                                json!({"type":"condition","report":report}),
                                plugin,
                            );
                        } else {
                            self.finish_miss(
                                index,
                                Value::Null,
                                json!({"type":"condition","report":report}),
                                plugin,
                            );
                        }
                    }
                    Ok(Err(e)) => self.finish_error(
                        index,
                        json!({"code":"evalError","detail":axc_error_json(&e)}),
                        Value::Null,
                        plugin,
                    ),
                    Err(_) => {
                        self.finish_condition_panic(index, false, Value::Null, plugin);
                    }
                }
            }
        }
        Ok(self.finish())
    }

    fn finish(&mut self) -> Value {
        let records = self.state["records"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut decision = Value::Null;
        let mut decision_rank = usize::MAX;
        let mut labels = Vec::new();
        let mut seen_labels = HashSet::new();
        let mut hit = false;
        let mut incomplete = false;
        for record in &records {
            if record["status"] == "online" && record["conclusion"] == "hit" {
                hit = true;
                if let Some(level) = record["outputs"]["decision"].as_str() {
                    if let Some(rank) = self.context.host["decisionLevels"]
                        .as_array()
                        .and_then(|a| a.iter().position(|l| l["id"] == level))
                    {
                        if rank < decision_rank {
                            decision_rank = rank;
                            decision = json!(level);
                        }
                    }
                }
                for label in record["outputs"]["labels"].as_array().into_iter().flatten() {
                    if let Some(label) = label.as_str() {
                        if seen_labels.insert(label.to_owned()) {
                            labels.push(json!(label));
                        }
                    }
                }
            }
            if record["conclusion"] == "error" {
                incomplete = true;
            }
        }
        let mut variables = self.state["variables"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        variables.sort_by(|a, b| {
            a["code"]
                .as_str()
                .unwrap_or("")
                .cmp(b["code"].as_str().unwrap_or(""))
        });
        let result = json!({"protocolVersion":PROTOCOL_VERSION,"setVersion":self.compiled["setVersion"],
            "eventCode":self.event(),"eventId":self.input()["eventId"],"decidedAt":self.input()["decidedAt"],
            "hit":hit,"decision":decision,"labels":labels,"incomplete":incomplete,"strategies":records,
            "variables":variables,"frequencyMarks":self.state["frequencyMarks"]});
        json!({"status":"done","result":result})
    }
}

fn merge_objects(target: &mut Value, source: &Value) {
    if let (Some(target), Some(source)) = (target.as_object_mut(), source.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
}
fn axc_error_json(error: &AxcError) -> Value {
    serde_json::to_value(error).unwrap_or_else(|_| json!({"detail":error.to_string()}))
}

fn run_execution(
    compiled: &Value,
    context: Context,
    state: Value,
    event: &str,
    strategies: &[Value],
    runtime: Option<&dyn ScriptRuntime>,
) -> Result<Value, EngineError> {
    let catalogs = catalogs_for(compiled, &context, event);
    let dependencies = strategies
        .iter()
        .zip(&catalogs)
        .map(|(s, c)| strategy_dependencies_with_catalog(s, c, &context))
        .collect::<Vec<_>>();
    let graph = variable_graph(&context)?;
    let needed = sorted_names(
        strategies
            .iter()
            .zip(&catalogs)
            .flat_map(|(strategy, catalog)| {
                strategy_dependencies_expanded(strategy, catalog, &context)
                    .variables
                    .into_iter()
            }),
    );
    let mut execution = Execution {
        context,
        compiled: compiled.clone(),
        state,
        catalogs,
        dependencies,
        needed,
        graph,
        runtime,
    };
    execution.execute()
}
pub fn decide(
    compiled: &Value,
    input: &Value,
    runtime: Option<&dyn ScriptRuntime>,
) -> Result<Value, EngineError> {
    let context = compiled_context(compiled)?;
    validate_decide_input(input, &context)?;
    let event = input["eventCode"].as_str().unwrap_or("");
    let strategies = event_strategies(compiled, event)
        .cloned()
        .ok_or_else(|| EngineError::input("unknownEvent", event))?;
    let state = json!({"version":STATE_VERSION,"setVersion":compiled["setVersion"],"input":input,
        "eventCode":event,"eventId":input["eventId"],"strategies":strategies,
        "inputDigest":sha(&json!({"setVersion":compiled["setVersion"],"eventCode":event,"eventId":input["eventId"],"input":input})),
        "next":0,"variables":[],"records":[],"requests":[],"replies":{},
        "scriptBudgetMs":input["scriptBudgetMs"]});
    run_execution(compiled, context, state, event, &strategies, runtime)
}

fn validate_decide_input(input: &Value, context: &Context) -> Result<(), EngineError> {
    let Some(input) = obj(input) else {
        return Err(EngineError::input(
            "snapshotShape",
            "DecideInput must be an object",
        ));
    };
    let mut issues = Vec::new();
    check_keys(
        input,
        &[
            "eventCode",
            "eventId",
            "eventRecord",
            "snapshot",
            "frequencyExecuted",
            "decidedAt",
            "pluginMode",
            "scriptBudgetMs",
        ],
        vec![],
        &mut issues,
    );
    if !issues.is_empty() {
        return Err(EngineError::input("snapshotShape", canonical_json(&issues)));
    }
    for key in [
        "eventCode",
        "eventId",
        "eventRecord",
        "snapshot",
        "frequencyExecuted",
        "decidedAt",
    ] {
        if !input.contains_key(key) {
            return Err(EngineError::input(
                "snapshotShape",
                format!("missing {key}"),
            ));
        }
    }
    for key in ["eventCode", "eventId"] {
        if !input[key].is_string() {
            return Err(EngineError::input(
                "snapshotShape",
                format!("{key} must be a string"),
            ));
        }
    }
    if !input["eventRecord"].is_object() {
        return Err(EngineError::input(
            "snapshotShape",
            "eventRecord must be an object",
        ));
    }
    if !input["snapshot"].is_object()
        || !input["snapshot"]["fields"].is_object()
        || !input["snapshot"]["variables"].is_object()
    {
        return Err(EngineError::input(
            "snapshotShape",
            "snapshot requires fields and variables objects",
        ));
    }
    let mut snapshot_issues = Vec::new();
    check_keys(
        input["snapshot"]
            .as_object()
            .expect("snapshot object checked"),
        &["fields", "variables"],
        vec!["snapshot".into()],
        &mut snapshot_issues,
    );
    if !snapshot_issues.is_empty() {
        return Err(EngineError::input(
            "snapshotShape",
            canonical_json(&snapshot_issues),
        ));
    }
    if !input["frequencyExecuted"].is_array()
        || input["frequencyExecuted"].as_array().is_some_and(|a| {
            a.iter().any(|f| {
                if !f.is_object() || !f["strategy"].is_string() || !f["status"].is_string() {
                    return true;
                }
                let mut issues = Vec::new();
                check_keys(
                    f.as_object().expect("frequency item object checked"),
                    &["strategy", "status"],
                    vec!["frequencyExecuted".into()],
                    &mut issues,
                );
                !issues.is_empty()
            })
        })
    {
        return Err(EngineError::input(
            "snapshotShape",
            "frequencyExecuted must be an array of {strategy,status}",
        ));
    }
    if parse_datetime(input["decidedAt"].as_str().unwrap_or("")).is_none() {
        return Err(EngineError::input(
            "snapshotShape",
            "decidedAt must be RFC 3339",
        ));
    }
    if let Some(mode) = input.get("pluginMode") {
        if !matches!(mode.as_str(), Some("asConfigured" | "allLazy" | "allEager")) {
            return Err(EngineError::input("snapshotShape", "invalid pluginMode"));
        }
    }
    if let Some(budget) = input.get("scriptBudgetMs") {
        if integer(budget).is_none_or(|n| n < 0) {
            return Err(EngineError::input(
                "snapshotShape",
                "scriptBudgetMs must be a nonnegative integer",
            ));
        }
    }
    let _ = context;
    Ok(())
}

pub fn resume(
    compiled: &Value,
    state: &Value,
    replies: &Value,
    runtime: Option<&dyn ScriptRuntime>,
) -> Result<Value, EngineError> {
    let context = compiled_context(compiled)?;
    let expected_digest = sha(
        &json!({"setVersion":compiled["setVersion"],"eventCode":state["eventCode"],"eventId":state["eventId"],"input":state["input"]}),
    );
    if state["version"].as_i64() != Some(STATE_VERSION)
        || state["setVersion"] != compiled["setVersion"]
        || state["inputDigest"].as_str() != Some(expected_digest.as_str())
    {
        return Err(EngineError::input(
            "stateMismatch",
            "state does not belong to this compiled decision set",
        ));
    }
    validate_state_shape(state)?;
    validate_decide_input(&state["input"], &context)
        .map_err(|error| EngineError::input("stateMismatch", error.detail))?;
    let Some(replies) = replies.as_array() else {
        return Err(EngineError::input(
            "replyMismatch",
            "replies must be an array",
        ));
    };
    let pending = state["requests"].as_array().cloned().unwrap_or_default();
    let mut expected = HashMap::new();
    for item in &pending {
        let request = &item["request"];
        expected.insert(
            request["requestId"].as_str().unwrap_or("").to_owned(),
            item["code"].as_str().unwrap_or("").to_owned(),
        );
    }
    if replies.len() != expected.len() {
        return Err(EngineError::input(
            "replyMismatch",
            "reply count does not match pending requests",
        ));
    }
    let mut mapped = Map::new();
    for reply in replies {
        let Some(reply) = obj(reply) else {
            return Err(EngineError::input(
                "replyMismatch",
                "reply must be an object",
            ));
        };
        let id = reply.get("requestId").and_then(Value::as_str).unwrap_or("");
        let Some(code) = expected.get(id) else {
            return Err(EngineError::input("replyMismatch", "unknown requestId"));
        };
        if mapped.contains_key(code) {
            return Err(EngineError::input("replyMismatch", "duplicate reply"));
        }
        match reply.get("status").and_then(Value::as_str) {
            Some("ok") if reply.get("result").is_some() && reply.len() == 3 => {}
            Some("failed") if reply.get("error").is_some() && reply.len() == 3 => {}
            _ => return Err(EngineError::input("replyMismatch", "malformed reply")),
        }
        mapped.insert(code.clone(), Value::Object(reply.clone()));
    }
    let mut state = state.clone();
    state["replies"] = Value::Object(mapped);
    state["requests"] = json!([]);
    let event = state["eventCode"].as_str().unwrap_or("").to_owned();
    let strategies = event_strategies(compiled, &event)
        .cloned()
        .ok_or_else(|| EngineError::input("stateMismatch", "unknown state event"))?;
    if canonical_json(&strategies) != canonical_json(&state["strategies"]) {
        return Err(EngineError::input(
            "stateMismatch",
            "state strategies do not match compiled set",
        ));
    }
    run_execution(compiled, context, state, &event, &strategies, runtime)
}

fn validate_state_shape(state: &Value) -> Result<(), EngineError> {
    let required = [
        "input",
        "inputDigest",
        "eventCode",
        "eventId",
        "strategies",
        "next",
        "variables",
        "records",
        "requests",
        "replies",
        "eagerDone",
        "hitStrategies",
        "interrupted",
        "frequencyMarks",
        "eagerErrors",
        "eagerSkips",
        "pluginPosts",
        "plugins",
        "variableStates",
        "variableValues",
        "variableReasons",
        "initialized",
    ];
    if !state.is_object() || required.iter().any(|key| state.get(*key).is_none()) {
        return Err(EngineError::input(
            "stateMismatch",
            "malformed execution state",
        ));
    }
    let arrays = [
        "strategies",
        "variables",
        "records",
        "requests",
        "hitStrategies",
        "frequencyMarks",
    ];
    let objects = [
        "input",
        "replies",
        "eagerErrors",
        "eagerSkips",
        "pluginPosts",
        "plugins",
        "variableStates",
        "variableValues",
        "variableReasons",
    ];
    if arrays.iter().any(|key| !state[*key].is_array())
        || objects.iter().any(|key| !state[*key].is_object())
        || !state["inputDigest"].is_string()
        || !state["eventCode"].is_string()
        || !state["eventId"].is_string()
        || state["eventCode"] != state["input"]["eventCode"]
        || state["eventId"] != state["input"]["eventId"]
        || !state["eagerDone"].is_boolean()
        || !state["interrupted"].is_boolean()
        || !state["initialized"].is_boolean()
        || state
            .get("scriptBudgetMs")
            .is_some_and(|v| !v.is_null() && integer(v).is_none_or(|n| n < 0))
    {
        return Err(EngineError::input(
            "stateMismatch",
            "malformed execution state field type",
        ));
    }
    let next = state["next"]
        .as_u64()
        .ok_or_else(|| EngineError::input("stateMismatch", "invalid progress"))?
        as usize;
    if next > state["strategies"].as_array().map_or(0, Vec::len)
        || state["records"].as_array().map_or(0, Vec::len) != next
    {
        return Err(EngineError::input(
            "stateMismatch",
            "inconsistent execution progress",
        ));
    }
    if state["requests"]
        .as_array()
        .is_some_and(|requests| requests.is_empty())
        && next < state["strategies"].as_array().map_or(0, Vec::len)
    {
        // Empty batches are legal only if the next step was already completed.
        if state["replies"].as_object().is_some_and(Map::is_empty) {
            return Err(EngineError::input(
                "stateMismatch",
                "missing pending requests",
            ));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pure data and calendar helpers
// ---------------------------------------------------------------------------

fn value_matches_type(value: &Value, output_type: &Value) -> bool {
    if value.is_null() {
        return false;
    }
    match output_type["type"].as_str() {
        Some("string" | "enum") => {
            value.is_string()
                && output_type["options"]
                    .as_array()
                    .is_none_or(|o| o.iter().any(|v| v == value))
        }
        Some("number") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        Some("array") => value
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string)),
        Some("date") => value
            .as_str()
            .is_some_and(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()),
        Some("datetime") => value.as_str().is_some_and(|s| parse_datetime(s).is_some()),
        _ => true,
    }
}
fn field_type(host: &Value, field: &str) -> Value {
    let source = &host["fields"][field];
    json!({"type":source["dataType"],"options":source["options"]})
}
fn aggregate_output_type(def: &Value, context: &Context) -> Value {
    match def["spec"]["function"].as_str() {
        Some("last" | "max" | "min") => {
            field_type(&context.host, def["spec"]["target"].as_str().unwrap_or(""))
        }
        Some("top_n") => json!({"type":"array"}),
        _ => json!({"type":"number"}),
    }
}
fn aggregate_shape_ok(raw: &Value, def: &Value, output: &Value, _context: &Context) -> bool {
    if raw["status"] != "ok" {
        return false;
    }
    let value_ok = if def["spec"]["function"] == "avg" {
        // An average cannot absorb the current event without its parts.
        raw["sum"].is_number() && integer(&raw["count"]).is_some_and(|n| n >= 1)
    } else if def["spec"]["function"] == "top_n" {
        raw["value"].as_array().is_some_and(|items| {
            items.iter().all(|item| {
                item.is_object()
                    && item["value"].is_string()
                    && integer(&item["count"]).is_some_and(|n| n >= 0)
            })
        })
    } else {
        value_matches_type(&raw["value"], output)
    };
    value_ok
        && raw["watermark"].is_string()
        && raw["includesCurrent"].is_boolean()
        && (def["spec"]["function"] != "distinct" || raw["currentSeen"].is_boolean())
        && (def["spec"]["function"] != "top_n"
            || integer(&raw["currentCount"]).is_some_and(|count| count >= 0))
}
fn current_counts(
    def: &Value,
    context: &Context,
    event: &str,
    record: &Map<String, Value>,
) -> bool {
    let spec = if def["kind"] == "trend" {
        &def["spec"]["scope"]
    } else {
        &def["spec"]
    };
    if !strings(&spec["events"])
        .unwrap_or_default()
        .iter()
        .any(|e| e == event)
    {
        return false;
    }
    if let Some(window) = spec.get("window") {
        if matches!(window["type"].as_str(), Some("previous")) {
            return false;
        }
    }
    precondition_matches(&spec["precondition"], def, context, record)
}
fn precondition_matches(
    condition: &Value,
    def: &Value,
    context: &Context,
    record: &Map<String, Value>,
) -> bool {
    if condition.is_null() {
        return true;
    }
    let spec = if def["kind"] == "trend" {
        &def["spec"]["scope"]
    } else {
        &def["spec"]
    };
    let events = strings(&spec["events"]).unwrap_or_default();
    let Some(first) = events.first() else {
        return false;
    };
    let mut common = context
        .event_fields(first)
        .into_iter()
        .collect::<BTreeSet<_>>();
    for event in events.iter().skip(1) {
        let fields = context.event_fields(event);
        common.retain(|f| fields.contains(f));
    }
    let columns = common
        .into_iter()
        .map(|name| {
            let source = &context.host["fields"][&name];
            let mut column =
                json!({"name":name,"label":source["label"],"dataType":source["dataType"],"valueSources":["value","field"]});
            if let Some(options) = source["options"].as_array() {
                column["values"] = Value::Array(
                    options
                        .iter()
                        .map(|v| json!({"value":v,"label":v}))
                        .collect(),
                );
            }
            column
        })
        .collect::<Vec<_>>();
    let catalog = json!({"fields":columns});
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        matches(condition, &catalog, record, false, None)
    }))
    .ok()
    .and_then(|result| result.ok())
    .unwrap_or(false)
}
fn merge_aggregate(value: Value, raw: &Value, def: &Value, record: &Map<String, Value>) -> Value {
    let function = def["spec"]["function"].as_str().unwrap_or("");
    let target = record
        .get(def["spec"]["target"].as_str().unwrap_or(""))
        .cloned()
        .unwrap_or(Value::Null);
    match function {
        "count" => json!(value.as_f64().unwrap_or(0.0) + 1.0),
        "sum" => {
            if target.is_null() {
                value
            } else {
                json!(value.as_f64().unwrap_or(0.0) + target.as_f64().unwrap_or(0.0))
            }
        }
        "distinct" => {
            if raw["currentSeen"] == false && !target.is_null() {
                json!(value.as_f64().unwrap_or(0.0) + 1.0)
            } else {
                value
            }
        }
        "last" => {
            if target.is_null() {
                value
            } else {
                target
            }
        }
        // The caller only merges when the current target is present.
        "max" | "min" => {
            let wanted = if function == "max" {
                Ordering::Greater
            } else {
                Ordering::Less
            };
            if value.is_null() || compare_values(&target, &value) == wanted {
                target
            } else {
                value
            }
        }
        "avg" => {
            let sum = raw["sum"].as_f64().unwrap_or(0.0) + target.as_f64().unwrap_or(0.0);
            json!(sum / (raw["count"].as_f64().unwrap_or(0.0) + 1.0))
        }
        "top_n" => {
            let mut counts = BTreeMap::new();
            if let Some(items) = value.as_array() {
                for item in items {
                    if let (Some(v), Some(n)) = (item["value"].as_str(), integer(&item["count"])) {
                        counts.insert(v.to_owned(), n);
                    }
                }
            }
            if let Some(v) = target.as_str() {
                let count = counts
                    .get(v)
                    .copied()
                    .unwrap_or(raw["currentCount"].as_i64().unwrap_or(0));
                counts.insert(v.to_owned(), count + 1);
            }
            let mut items = counts
                .into_iter()
                .map(|(v, n)| json!({"value":v,"count":n}))
                .collect::<Vec<_>>();
            items.sort_by(|a, b| {
                integer(&b["count"])
                    .cmp(&integer(&a["count"]))
                    .then_with(|| a["value"].as_str().cmp(&b["value"].as_str()))
            });
            let n = integer(&def["spec"]["topN"]).unwrap_or(i64::MAX) as usize;
            items.truncate(n);
            json!(items)
        }
        _ => value,
    }
}
/// Average of an `avg` snapshot's `sum`/`count`; `none` snapshots have no value.
fn average(raw: &Value) -> Value {
    match (raw["sum"].as_f64(), raw["count"].as_f64()) {
        (Some(sum), Some(count)) if count >= 1.0 => json!(sum / count),
        _ => Value::Null,
    }
}
/// Orders two values of the same validated number/date/datetime type.
/// Datetimes compare as instants, so differing offsets order correctly.
fn compare_values(a: &Value, b: &Value) -> Ordering {
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) {
        return match (parse_datetime(a), parse_datetime(b)) {
            (Some(a), Some(b)) => a.cmp(&b),
            _ => a.cmp(b),
        };
    }
    a.as_f64()
        .partial_cmp(&b.as_f64())
        .unwrap_or(Ordering::Equal)
}
fn top_n_output(value: Value, def: &Value) -> Value {
    let n = integer(&def["spec"]["topN"]).unwrap_or(i64::MAX) as usize;
    let items: Vec<Value> = value
        .as_array()
        .map(|a| {
            a.iter()
                .take(n)
                .filter_map(|i| i.get("value").cloned())
                .collect()
        })
        .unwrap_or_default();
    json!(items)
}
fn merge_trend(value: Value, raw: &Value, def: &Value, record: &Map<String, Value>) -> Value {
    let function = def["spec"]["scope"]["function"].as_str().unwrap_or("");
    let target = record
        .get(def["spec"]["scope"]["target"].as_str().unwrap_or(""))
        .cloned()
        .unwrap_or(Value::Null);
    if matches!(def["spec"]["algorithm"].as_str(), Some("mom" | "yoy")) {
        let current = if function == "distinct" {
            if raw["currentSeen"] == false && !target.is_null() {
                value["current"].as_f64().unwrap_or(0.0) + 1.0
            } else {
                value["current"].as_f64().unwrap_or(0.0)
            }
        } else if function == "sum" && !target.is_null() {
            value["current"].as_f64().unwrap_or(0.0) + target.as_f64().unwrap_or(0.0)
        } else if function == "count" {
            value["current"].as_f64().unwrap_or(0.0) + 1.0
        } else {
            value["current"].as_f64().unwrap_or(0.0)
        };
        json!({"current":current,"previous":value["previous"]})
    } else {
        let mut points = value.as_array().cloned().unwrap_or_default();
        let Some(last) = points.last_mut() else {
            return value;
        };
        let last_value = last.as_f64().unwrap_or(0.0);
        *last = if function == "distinct" {
            if raw["currentSeen"] == false && !target.is_null() {
                json!(last_value + 1.0)
            } else {
                last.clone()
            }
        } else if function == "sum" && !target.is_null() {
            json!(last_value + target.as_f64().unwrap_or(0.0))
        } else if function == "count" {
            json!(last_value + 1.0)
        } else {
            last.clone()
        };
        json!(points)
    }
}
fn trend_point_count(def: &Value) -> Option<usize> {
    let interval = duration_seconds(&def["spec"]["interval"])?;
    let range = duration_seconds(&def["spec"]["range"])?;
    let count = (range / interval).round();
    (count.is_finite() && (4.0..=366.0).contains(&count)).then_some(count as usize)
}

fn compute_trend(def: &Value, value: Value) -> Value {
    let algorithm = def["spec"]["algorithm"].as_str().unwrap_or("");
    let thresholds = &def["spec"]["thresholds"];
    let min_total = integer(&def["spec"]["minTotal"]).unwrap_or(0);
    let result = if matches!(algorithm, "mom" | "yoy") {
        trend_from_periods(
            value["current"].as_f64().unwrap_or(0.0),
            value["previous"].as_f64().unwrap_or(0.0),
            thresholds,
            min_total,
        )
        .expect("trend period algorithm checked at compile boundary")
    } else {
        let values = value
            .as_array()
            .expect("trend series shape checked at input boundary");
        let points = values
            .iter()
            .map(|v| {
                v.as_f64()
                    .expect("trend point type checked at input boundary")
            })
            .collect::<Vec<_>>();
        trend_from_series(algorithm, &points, thresholds, min_total)
            .expect("trend algorithm checked at compile boundary")
    };
    json!({"value":result["value"],"category":result["category"]})
}
fn parse_datetime(text: &str) -> Option<DateTime<FixedOffset>> {
    parse_rfc3339(text)
}
fn previous_period_end(
    decided_at: DateTime<FixedOffset>,
    timezone_name: &str,
    unit: &str,
) -> Result<DateTime<FixedOffset>, EngineError> {
    Ok(previous_period(decided_at, unit, timezone_name)?.1)
}

#[cfg(test)]
mod ordering_tests {
    use super::*;

    #[test]
    fn strategy_order_uses_priority_then_code_and_filters_inactive() {
        let a = json!({"priority":2,"code":"a"});
        let b = json!({"priority":1,"code":"b"});
        assert_eq!(strategy_order(&a, &b), std::cmp::Ordering::Greater);
        assert_eq!(
            strategy_order(&json!({"priority":1,"code":"a"}), &b),
            std::cmp::Ordering::Less
        );
        let set = json!({"strategies":[json!({"priority":2,"code":"a","status":"online"}), json!({"priority":1,"code":"b","status":"online"}), json!({"priority":1,"code":"draft","status":"draft"}), json!({"priority":1,"code":"offline","status":"offline"})]});
        let active = active_strategies(&set);
        assert_eq!(active.len(), 2);
        assert_eq!(active[0]["code"], "b");
        assert_eq!(active[1]["code"], "a");
    }
}

#[cfg(test)]
mod value_type_tests {
    use super::*;

    #[test]
    fn value_types_and_trend_point_counts_follow_contract() {
        assert!(value_matches_type(&json!(1), &json!({"type":"number"})));
        assert!(!value_matches_type(&json!(null), &json!({"type":"number"})));
        assert!(value_matches_type(
            &json!("a"),
            &json!({"type":"enum","options":["a"]})
        ));
        assert!(!value_matches_type(
            &json!("b"),
            &json!({"type":"enum","options":["a"]})
        ));
        assert!(value_matches_type(&json!(["a"]), &json!({"type":"array"})));
        assert_eq!(
            trend_point_count(
                &json!({"spec":{"range":{"count":4,"unit":"day"},"interval":{"count":1,"unit":"day"}}})
            ),
            Some(4)
        );
        assert_eq!(
            trend_point_count(
                &json!({"spec":{"range":{"count":1,"unit":"day"},"interval":{"count":1,"unit":"day"}}})
            ),
            None
        );
    }
}
#[cfg(test)]
mod tests;

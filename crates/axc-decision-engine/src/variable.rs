//! Variable definitions: validation, output types, dependencies and JSON Schema.
mod schema;

use crate::host::{
    AGGREGATIONS, NATURAL_UNITS, array_len, at, at_index, descriptor_value_valid, duplicate,
    enum_value, event_field_set, field_catalog, field_known, int_range, int_value, length_ok,
    max_lag_limit, object_keys, required, shared_event_fields, string, unit_value,
};
use crate::protocol::{
    CEL_RESERVED, EngineError, OUTPUT_TYPES, axc_issues, canonical_json, duration_seconds, issue,
    issue1, sort_issues, unit_seconds,
};
use axc_eval::PathItem;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type Issues = Vec<Value>;
const SCRIPT_INPUT_RULE: &str = r"^[a-zA-Z_][a-zA-Z0-9_]{0,31}$";
const CODE_RULE: &str = r"^[a-z][a-z0-9_]{1,63}$";
const NEAR_MAX: [(&str, i64); 8] = [
    ("second", 3600),
    ("minute", 1440),
    ("hour", 720),
    ("day", 366),
    ("week", 104),
    ("month", 24),
    ("quarter", 8),
    ("year", 5),
];

/// Validate one saved definition against a host and all other saved definitions.
/// Definitions with the same code are excluded from duplicate-name checks.
pub fn validate_variable(
    def: &Value,
    host: &Value,
    variables: &Value,
) -> Result<Vec<Value>, EngineError> {
    crate::host::validate_host_checked(host)?;
    Ok(validate_variable_inner(def, host, variables))
}

pub(crate) fn validate_variable_inner(def: &Value, host: &Value, variables: &Value) -> Vec<Value> {
    let mut issues = Vec::new();
    let Some(map) = object_keys(
        def,
        &["version", "code", "name", "description", "kind", "spec"],
        &[],
        &mut issues,
    ) else {
        sort_issues(&mut issues);
        return issues;
    };
    if let Some(version) = required(map, "version", &[], &mut issues) {
        let path = vec!["version".into()];
        if int_value(version, &path, &mut issues).is_some_and(|value| value != 1) {
            issues.push(issue("type", path, json!({"expected": "integer"})));
        }
    }
    let mut own_code = None;
    if let Some(code) = required(map, "code", &[], &mut issues) {
        if let Some(code) = string(code, &["code".into()], &mut issues) {
            own_code = Some(code.to_owned());
            validate_code(code, host, variables, &mut issues);
        }
    }
    if let Some(name) = required(map, "name", &[], &mut issues) {
        if let Some(name) = string(name, &["name".into()], &mut issues) {
            length_ok(name, 1, 32, &["name".into()], &mut issues);
        }
    }
    if let Some(description) = required(map, "description", &[], &mut issues) {
        if let Some(description) = string(description, &["description".into()], &mut issues) {
            length_ok(description, 0, 64, &["description".into()], &mut issues);
        }
    }
    let kind = required(map, "kind", &[], &mut issues).and_then(|value| {
        let path = vec!["kind".into()];
        let text = string(value, &path, &mut issues)?;
        if ["aggregate", "trend", "lookup", "expression", "script"].contains(&text) {
            Some(text)
        } else {
            issues.push(issue1("unknownKind", path, "kind", value.clone()));
            None
        }
    });
    if let (Some(kind), Some(spec)) = (kind, required(map, "spec", &[], &mut issues)) {
        if kind == "aggregate" {
            validate_aggregate(spec, host, &mut issues);
        } else if kind == "trend" {
            validate_trend(spec, host, &mut issues);
        } else if kind == "lookup" {
            validate_lookup(spec, host, &mut issues);
        } else if kind == "expression" {
            validate_expression(spec, host, variables, own_code.as_deref(), &mut issues);
        } else {
            validate_script(spec, host, variables, own_code.as_deref(), &mut issues);
        }
    }
    if issues.is_empty()
        && let Some(code) = own_code.as_deref()
    {
        let mut catalog = variables
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|def| def["code"].as_str() != Some(code))
            .collect::<Vec<_>>();
        catalog.push(def.clone());
        for mut cycle in crate::host::detect_dependency_cycles(host, &Value::Array(catalog)) {
            let involves_current = cycle["params"]["cycle"]
                .as_str()
                .is_some_and(|cycle| cycle.split('>').any(|node| node == code));
            if involves_current {
                cycle["path"] = json!(["spec"]);
                issues.push(cycle);
            }
        }
    }
    sort_issues(&mut issues);
    issues
}

fn validate_code(code: &str, host: &Value, variables: &Value, issues: &mut Issues) {
    let path = vec!["code".into()];
    if CEL_RESERVED.contains(&code) {
        issues.push(issue1("reservedWord", path.clone(), "value", json!(code)));
    } else if !Regex::new(CODE_RULE).expect("static regex").is_match(code) {
        issues.push(issue("pattern", path.clone(), json!({"rule": CODE_RULE})));
    }
    if field_known(host, code)
        || variables.as_array().is_some_and(|defs| {
            // validate_variable edits one definition: omit the first saved entry
            // with the same code. Whole-catalog duplicate checks happen in Context.
            let mut skipped_current = false;
            defs.iter().any(|other| {
                if other["code"].as_str() != Some(code) {
                    return false;
                }
                if !skipped_current {
                    skipped_current = true;
                    return false;
                }
                true
            })
        })
    {
        issues.push(issue1("duplicate", path, "value", json!(code)));
    }
}

fn validate_duration(
    value: &Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<(i64, String, f64)> {
    let map = object_keys(value, &["count", "unit"], path, issues)?;
    let count = int_range(
        required(map, "count", path, issues)?,
        1,
        None,
        &at(path, "count"),
        issues,
    )?;
    let unit = unit_value(
        required(map, "unit", path, issues)?,
        &at(path, "unit"),
        issues,
    )?;
    Some((count, unit.to_owned(), unit_seconds(unit)? * count as f64))
}

fn validate_events(
    value: &Value,
    host: &Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Vec<String> {
    let Some(values) = array_len(value, 1, 10, path, issues) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for (index, value) in values.iter().enumerate() {
        let item_path = at_index(path, index);
        if let Some(event) = string(value, &item_path, issues) {
            if !host["events"]
                .as_object()
                .is_some_and(|map| map.contains_key(event))
            {
                issues.push(issue1("unknownEvent", item_path, "event", json!(event)));
            }
            events.push(event.to_owned());
        }
    }
    duplicate(&events, path, issues);
    events
}

fn validate_group_by(
    value: &Value,
    shared: &BTreeSet<String>,
    path: &[PathItem],
    issues: &mut Issues,
) -> Vec<String> {
    let Some(values) = array_len(value, 1, 5, path, issues) else {
        return Vec::new();
    };
    let mut fields = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if let Some(field) = string(value, &at_index(path, index), issues) {
            validate_scope_field(field, shared, &at_index(path, index), issues);
            fields.push(field.to_owned());
        }
    }
    duplicate(&fields, path, issues);
    fields
}

fn validate_scope_field(
    field: &str,
    shared: &BTreeSet<String>,
    path: &[PathItem],
    issues: &mut Issues,
) {
    if !shared.contains(field) {
        // The caller rewrites unknownField to fieldNotShared when the host knows the field.
        issues.push(issue1("unknownField", path.to_vec(), "field", json!(field)));
    }
}

fn scope_catalog(host: &Value, events: &[String]) -> (Value, BTreeSet<String>) {
    let shared = if events.is_empty()
        || events.iter().any(|event| {
            !host["events"]
                .as_object()
                .is_some_and(|map| map.contains_key(event))
        }) {
        // Invalid event lists already have their own issue; do not derive shared-field errors.
        host["fields"]
            .as_object()
            .map(|fields| fields.keys().cloned().collect())
            .unwrap_or_default()
    } else {
        shared_event_fields(host, events)
    };
    let mut names: Vec<String> = shared.iter().cloned().collect();
    names.sort();
    (field_catalog(host, &names), shared)
}

fn normalize_scope_field_issues(issues: &mut Issues, host: &Value) {
    for item in issues {
        if item["code"] == "unknownField" {
            if let Some(field) = item["params"]["field"].as_str() {
                if field_known(host, field) {
                    item["code"] = json!("fieldNotShared");
                }
            }
        }
    }
}

fn validate_precondition(
    value: &Value,
    catalog: &Value,
    host: &Value,
    path: &[PathItem],
    issues: &mut Issues,
) {
    if value.is_null() {
        return;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        axc_eval::validate_condition(value, catalog, false)
    }));
    match result {
        Ok(Ok(reported)) => {
            for item in reported {
                let mut issue_path = path.to_vec();
                issue_path.extend(item.path);
                issues.push(issue(
                    &item.code,
                    issue_path,
                    Value::Object(item.params.unwrap_or_default()),
                ));
            }
        }
        Ok(Err(error)) => {
            let mut passed = axc_issues(error, path.to_vec());
            normalize_scope_field_issues(&mut passed, host);
            issues.extend(passed);
        }
        Err(_) => issues.push(issue(
            "type",
            path.to_vec(),
            json!({"expected":"valid condition"}),
        )),
    }
}

fn validate_scope(
    value: &Value,
    host: &Value,
    path: &[PathItem],
    issues: &mut Issues,
    _trend: bool,
) -> Option<(Vec<String>, String, Option<String>)> {
    let keys = &[
        "events",
        "precondition",
        "groupBy",
        "function",
        "target",
        "topN",
    ][..];
    let map = object_keys(value, keys, path, issues)?;
    let events = required(map, "events", path, issues)
        .map(|value| validate_events(value, host, &at(path, "events"), issues))
        .unwrap_or_default();
    let (catalog, shared) = scope_catalog(host, &events);
    if let Some(value) = required(map, "precondition", path, issues) {
        validate_precondition(value, &catalog, host, &at(path, "precondition"), issues);
    }
    let group_by = required(map, "groupBy", path, issues)
        .map(|value| validate_group_by(value, &shared, &at(path, "groupBy"), issues))
        .unwrap_or_default();
    let function = required(map, "function", path, issues).and_then(|value| {
        let function_path = at(path, "function");
        let text = string(value, &function_path, issues)?;
        if AGGREGATIONS.contains(&text) {
            Some(text.to_owned())
        } else {
            issues.push(issue1(
                "unknownAggregation",
                function_path,
                "value",
                json!(text),
            ));
            None
        }
    });
    if let Some(function) = &function {
        if !host["aggregations"]
            .as_object()
            .is_some_and(|map| map.contains_key(function))
        {
            issues.push(issue1(
                "unknownAggregation",
                at(path, "function"),
                "value",
                json!(function),
            ));
        }
    }
    let mut target = None;
    if let Some(function) = &function {
        let capability = &host["aggregations"][function];
        let needs_target = capability.is_object()
            && capability["targetTypes"] != Value::Null
            && capability
                .as_object()
                .is_some_and(|map| map.contains_key("targetTypes"));
        if needs_target {
            if let Some(value) = required(map, "target", path, issues) {
                if let Some(field) = string(value, &at(path, "target"), issues) {
                    validate_scope_field(field, &shared, &at(path, "target"), issues);
                    if let Some(types) = capability["targetTypes"].as_array() {
                        let actual = &host["fields"][field]["dataType"];
                        if !types.iter().any(|value| value == actual) {
                            let choices =
                                types.iter().filter_map(Value::as_str).collect::<Vec<_>>();
                            issues.push(issue(
                                "targetType",
                                at(path, "target"),
                                json!({"expected": choices.join("|")}),
                            ));
                        }
                    }
                    target = Some(field.to_owned());
                }
            }
        } else if map.contains_key("target") {
            issues.push(issue("targetNotAllowed", at(path, "target"), json!({})));
        }
    }
    if let Some(function) = &function {
        if function == "top_n" {
            if let Some(value) = required(map, "topN", path, issues) {
                validate_top_n(
                    value,
                    &host["aggregations"][function],
                    &at(path, "topN"),
                    issues,
                );
            }
        } else if let Some(value) = map.get("topN") {
            forbidden(value, "topN", &at(path, "topN"), issues);
        }
    }
    let _ = group_by;
    normalize_scope_field_issues(issues, host);
    Some((events, function.clone().unwrap_or_default(), target))
}

fn forbidden(_value: &Value, key: &str, path: &[PathItem], issues: &mut Issues) {
    issues.push(issue1("unknownKey", path.to_vec(), "key", json!(key)));
}

fn validate_top_n(value: &Value, capability: &Value, path: &[PathItem], issues: &mut Issues) {
    let Some(n) = int_value(value, path, issues) else {
        return;
    };
    let range = &capability["topN"];
    let min = range["min"].as_i64().unwrap_or(i64::MIN);
    let max = range["max"].as_i64().unwrap_or(i64::MAX);
    if n < min || n > max {
        issues.push(issue(
            "outOfRange",
            path.to_vec(),
            json!({"min": min, "max": max}),
        ));
    }
}

fn validate_max_lag(
    value: &Value,
    window_type: Option<&str>,
    limit: Option<f64>,
    host: &Value,
    path: &[PathItem],
    issues: &mut Issues,
) {
    if value.is_null() {
        return;
    }
    if window_type == Some("previous") {
        issues.push(issue("maxLagNotAllowed", path.to_vec(), json!({})));
        return;
    }
    let Some((_, _, seconds)) = validate_duration(value, path, issues) else {
        return;
    };
    if let Some(limit) = limit.filter(|limit| seconds >= *limit) {
        issues.push(issue1(
            "maxLagTooLong",
            path.to_vec(),
            "limit",
            json!(limit as i64),
        ));
    }
    let fastest = host["channels"].as_array().and_then(|channels| {
        channels
            .iter()
            .filter_map(|channel| duration_seconds(&channel["lag"]))
            .reduce(f64::min)
    });
    if let Some(fastest) = fastest.filter(|value| value.is_finite()) {
        if seconds < fastest {
            issues.push(issue1(
                "noChannel",
                path.to_vec(),
                "fastest",
                json!(fastest as i64),
            ));
        }
    }
}

fn validate_aggregate(spec: &Value, host: &Value, issues: &mut Issues) {
    let path = vec!["spec".into()];
    let Some(map) = object_keys(
        spec,
        &[
            "events",
            "precondition",
            "groupBy",
            "function",
            "target",
            "topN",
            "window",
            "maxLag",
        ],
        &path,
        issues,
    ) else {
        return;
    };
    let mut scope_value = spec.clone();
    if let Some(scope_map) = scope_value.as_object_mut() {
        scope_map.remove("window");
        scope_map.remove("maxLag");
    }
    let scope = validate_scope(&scope_value, host, &path, issues, false);
    let window = required(map, "window", &path, issues);
    let mut window_type = None;
    let mut limit = None;
    if let Some(window) = window {
        window_type = validate_window(window, &at(&path, "window"), issues);
        if window_type.is_none() && window.get("type").and_then(Value::as_str) == Some("unbounded")
        {
            if let Some(function) = map.get("function").and_then(Value::as_str) {
                if host["aggregations"][function]["unbounded"] != true {
                    issues.push(issue1(
                        "windowNotAllowed",
                        at(&path, "window"),
                        "value",
                        json!("unbounded"),
                    ));
                }
            }
        }
        limit = window_type.as_deref().and_then(|kind| match kind {
            "near" => duration_seconds(window),
            "current" => window["unit"].as_str().and_then(unit_seconds),
            _ => None,
        });
    }
    if let Some(max_lag) = required(map, "maxLag", &path, issues) {
        let limit = if window_type.as_deref() == Some("previous") {
            None
        } else {
            limit
        };
        validate_max_lag(
            max_lag,
            window_type.as_deref(),
            limit,
            host,
            &at(&path, "maxLag"),
            issues,
        );
    }
    let _ = scope;
}

fn validate_window(value: &Value, path: &[PathItem], issues: &mut Issues) -> Option<String> {
    let map = object_keys(value, &["type", "count", "unit"], path, issues)?;
    let kind = enum_value(
        required(map, "type", path, issues)?,
        &["near", "current", "previous", "unbounded"],
        &at(path, "type"),
        issues,
    )?;
    if kind == "unbounded" {
        for key in ["count", "unit"] {
            if map.contains_key(key) {
                issues.push(issue1("unknownKey", at(path, key), "key", json!(key)));
            }
        }
        return None;
    }
    let count = int_value(
        required(map, "count", path, issues)?,
        &at(path, "count"),
        issues,
    );
    let unit = required(map, "unit", path, issues)
        .and_then(|value| unit_value(value, &at(path, "unit"), issues));
    if let Some(unit) = unit {
        if kind != "near" && !NATURAL_UNITS.contains(&unit) {
            issues.push(issue1(
                "windowNotAllowed",
                at(path, "unit"),
                "value",
                json!(unit),
            ));
        }
        if let Some(count) = count {
            if kind == "near" {
                let max = NEAR_MAX
                    .iter()
                    .find(|(name, _)| *name == unit)
                    .map(|(_, max)| *max)
                    .unwrap_or(0);
                if !(1..=max).contains(&count) {
                    issues.push(issue(
                        "outOfRange",
                        at(path, "count"),
                        json!({"min": 1, "max": max}),
                    ));
                }
            } else if count != 1 {
                issues.push(issue(
                    "outOfRange",
                    at(path, "count"),
                    json!({"min": 1, "max": 1}),
                ));
            }
        }
    }
    // The enclosing aggregate validates whether this function permits unbounded windows.
    Some(kind.to_owned())
}

fn validate_trend(spec: &Value, host: &Value, issues: &mut Issues) {
    let path = vec!["spec".into()];
    let Some(map) = object_keys(
        spec,
        &[
            "scope",
            "algorithm",
            "period",
            "offset",
            "range",
            "interval",
            "thresholds",
            "minTotal",
            "maxLag",
        ],
        &path,
        issues,
    ) else {
        return;
    };
    if let Some(scope) = required(map, "scope", &path, issues) {
        let scope_path = at(&path, "scope");
        if let Some(function) = scope["function"].as_str()
            && AGGREGATIONS.contains(&function)
            && !["count", "sum", "distinct"].contains(&function)
        {
            issues.push(issue1(
                "trendNeedsNumber",
                at(&scope_path, "function"),
                "value",
                json!(function),
            ));
        }
        validate_scope(scope, host, &scope_path, issues, true);
    }
    let algorithm = required(map, "algorithm", &path, issues).and_then(|value| {
        enum_value(
            value,
            &["mom", "yoy", "half", "slope", "streak"],
            &at(&path, "algorithm"),
            issues,
        )
    });
    if let Some(algorithm) = algorithm {
        for (key, algorithms) in [
            ("period", &["mom", "yoy"][..]),
            ("offset", &["yoy"][..]),
            ("range", &["half", "slope", "streak"][..]),
            ("interval", &["half", "slope", "streak"][..]),
        ] {
            let required_for = algorithms.contains(&algorithm);
            let item_path = at(&path, key);
            match (required_for, map.get(key)) {
                (true, None) => {
                    issues.push(issue("required", item_path, json!({})));
                }
                (true, Some(value)) => {
                    let _ = validate_duration(value, &item_path, issues);
                }
                (false, Some(value)) => forbidden(value, key, &item_path, issues),
                (false, None) => {}
            }
        }
    }
    if algorithm == Some("yoy") {
        if let (Some(period), Some(offset)) = (
            map.get("period").and_then(duration_seconds),
            map.get("offset").and_then(duration_seconds),
        ) {
            if offset < period {
                issues.push(issue("periodOverlap", at(&path, "period"), json!({})));
            }
        }
    }
    if let Some(algorithm) = algorithm {
        if ["half", "slope", "streak"].contains(&algorithm) {
            if let (Some(range), Some(interval)) = (
                map.get("range").and_then(duration_seconds),
                map.get("interval").and_then(duration_seconds),
            ) {
                if interval > 0.0 {
                    let points = (range / interval).round();
                    if !(4.0..=366.0).contains(&points) {
                        issues.push(issue(
                            "seriesPoints",
                            at(&path, "interval"),
                            json!({"points": points as i64, "min": 4, "max": 366}),
                        ));
                    }
                }
            }
        }
    }
    if let Some(thresholds) = required(map, "thresholds", &path, issues) {
        let threshold_path = at(&path, "thresholds");
        if let Some(thresholds) = object_keys(thresholds, &["up", "down"], &threshold_path, issues)
        {
            for key in ["up", "down"] {
                if let Some(value) = required(thresholds, key, &threshold_path, issues) {
                    let item_path = at(&threshold_path, key);
                    if let Some(number) = value.as_f64() {
                        if !number.is_finite() || number < 0.0 {
                            issues.push(issue(
                                "outOfRange",
                                item_path,
                                json!({"min": 0, "max": null}),
                            ));
                        }
                    } else {
                        issues.push(issue("type", item_path, json!({"expected": "number"})));
                    }
                }
            }
        }
    }
    if let Some(min_total) = required(map, "minTotal", &path, issues) {
        let _ = int_range(min_total, 0, None, &at(&path, "minTotal"), issues);
    }
    if let Some(max_lag) = required(map, "maxLag", &path, issues) {
        validate_max_lag(
            max_lag,
            None,
            max_lag_limit(&json!({"kind": "trend", "spec": spec})),
            host,
            &at(&path, "maxLag"),
            issues,
        );
    }
}

fn validate_lookup(spec: &Value, host: &Value, issues: &mut Issues) {
    let path = vec!["spec".into()];
    let Some(map) = object_keys(
        spec,
        &["provider", "config", "key", "onMissing"],
        &path,
        issues,
    ) else {
        return;
    };
    let provider = required(map, "provider", &path, issues)
        .and_then(|value| string(value, &at(&path, "provider"), issues));
    let config = required(map, "config", &path, issues);
    let mut descriptor = None;
    if let Some(provider) = provider {
        if let Some(definition) = host["providers"]
            .as_object()
            .and_then(|providers| providers.get(provider))
        {
            if let Some(config) = config {
                validate_provider_config(
                    config,
                    definition,
                    provider,
                    &at(&path, "config"),
                    &at(&path, "config"),
                    issues,
                );
                descriptor = resolve_provider_output(&definition["outputType"], config);
            }
        } else {
            issues.push(issue1(
                "unknownProvider",
                at(&path, "provider"),
                "value",
                json!(provider),
            ));
        }
    }
    if let Some(key) = required(map, "key", &path, issues) {
        if let Some(key) = string(key, &at(&path, "key"), issues) {
            if !field_known(host, key) {
                issues.push(issue1(
                    "unknownField",
                    at(&path, "key"),
                    "field",
                    json!(key),
                ));
            }
        }
    }
    if let Some(on_missing) = required(map, "onMissing", &path, issues) {
        validate_failure(
            on_missing,
            descriptor.as_ref(),
            &at(&path, "onMissing"),
            "onMissing",
            issues,
        );
    }
}

fn validate_provider_config(
    value: &Value,
    provider: &Value,
    provider_name: &str,
    path: &[PathItem],
    provider_path: &[PathItem],
    issues: &mut Issues,
) {
    let Some(config) = value.as_object() else {
        issues.push(issue("type", path.to_vec(), json!({"expected": "object"})));
        return;
    };
    let Some(declared) = provider["config"].as_array() else {
        return;
    };
    for key in config.keys() {
        if !declared
            .iter()
            .any(|item| item["key"].as_str() == Some(key))
        {
            issues.push(issue1("providerConfig", at(path, key), "key", json!(key)));
        }
    }
    for item in declared {
        let Some(key) = item["key"].as_str() else {
            continue;
        };
        let Some(value) = config.get(key) else {
            issues.push(issue1(
                "providerConfig",
                provider_path.to_vec(),
                "key",
                json!(key),
            ));
            continue;
        };
        let allowed = item["options"]
            .as_array()
            .is_some_and(|options| options.iter().any(|option| option == value));
        if !allowed {
            issues.push(issue1("providerConfig", at(path, key), "key", json!(key)));
        }
    }
    let _ = provider_name;
}

fn resolve_provider_output(output_type: &Value, config: &Value) -> Option<Value> {
    if output_type.get("byConfigKey").is_none() {
        return Some(output_type.clone());
    }
    let key = output_type["byConfigKey"].as_str()?;
    let selected = config.get(key)?.as_str()?;
    output_type["map"]
        .get(selected)
        .or_else(|| output_type.get("default"))
        .cloned()
}

fn validate_failure(
    value: &Value,
    output_type: Option<&Value>,
    path: &[PathItem],
    _name: &str,
    issues: &mut Issues,
) {
    let Some(map) = object_keys(value, &["mode", "value"], path, issues) else {
        return;
    };
    let mode = required(map, "mode", path, issues)
        .and_then(|value| enum_value(value, &["fail", "default"], &at(path, "mode"), issues));
    match mode {
        Some("fail") => {
            if map.contains_key("value") {
                issues.push(issue1(
                    "unknownKey",
                    at(path, "value"),
                    "key",
                    json!("value"),
                ));
            }
        }
        Some("default") => {
            if let Some(value) = required(map, "value", path, issues) {
                let Some(output_type) = output_type else {
                    return;
                };
                let expected_type = output_type["type"].as_str().unwrap_or("");
                if !descriptor_value_valid(value, output_type) {
                    issues.push(issue1(
                        "defaultValueType",
                        at(path, "value"),
                        "expected",
                        json!(expected_type),
                    ));
                }
            }
        }
        _ => {}
    }
}

fn cel_error_issues(error: &EngineError) -> Option<Issues> {
    fn decode(text: &str, depth: usize) -> Option<Issues> {
        if depth > 3 {
            return None;
        }
        let value: Value = serde_json::from_str(text).ok()?;
        match value {
            Value::Array(values) => Some(values),
            Value::String(inner) => decode(&inner, depth + 1),
            Value::Object(map) => decode(map.get("detail")?.as_str()?, depth + 1),
            _ => None,
        }
    }
    decode(&error.detail, 0)
}

fn validate_expression(
    spec: &Value,
    host: &Value,
    variables: &Value,
    own_code: Option<&str>,
    issues: &mut Issues,
) {
    let path = vec!["spec".into()];
    let Some(map) = object_keys(
        spec,
        &["event", "expression", "outputType", "onError", "tests"],
        &path,
        issues,
    ) else {
        return;
    };
    if let Some(event) = required(map, "event", &path, issues) {
        if !event.is_null() {
            if let Some(event) = string(event, &at(&path, "event"), issues) {
                if !host["events"]
                    .as_object()
                    .is_some_and(|events| events.contains_key(event))
                {
                    issues.push(issue1(
                        "unknownEvent",
                        at(&path, "event"),
                        "event",
                        json!(event),
                    ));
                }
            }
        }
    }
    if let Some(expression) = required(map, "expression", &path, issues) {
        if let Some(expression) = string(expression, &at(&path, "expression"), issues) {
            length_ok(expression, 1, 2000, &at(&path, "expression"), issues);
            if !expression.is_empty() {
                let known = expression_known(
                    host,
                    variables,
                    map.get("event").and_then(Value::as_str),
                    own_code,
                );
                match crate::cel::expression_references(expression, host, &known) {
                    Ok(_) => {}
                    Err(error) => {
                        if let Some(mut forwarded) = cel_error_issues(&error) {
                            for item in &mut forwarded {
                                if item["code"] == "expressionSyntax" {
                                    if let Some(detail) = item["params"]["detail"].as_str() {
                                        let detail = detail
                                            .strip_prefix("function '")
                                            .and_then(|text| text.strip_suffix("' is not allowed"))
                                            .unwrap_or(detail);
                                        item["params"]["detail"] = json!(detail);
                                    }
                                }
                                item["path"] = serde_json::to_value(at(&path, "expression"))
                                    .expect("path serializes");
                            }
                            issues.extend(forwarded);
                        } else {
                            issues.push(issue(
                                "expressionSyntax",
                                at(&path, "expression"),
                                json!({"detail": error.detail}),
                            ));
                        }
                    }
                }
            }
        }
    }
    let output_type = required(map, "outputType", &path, issues)
        .and_then(|value| enum_value(value, &OUTPUT_TYPES, &at(&path, "outputType"), issues));
    if let Some(on_error) = required(map, "onError", &path, issues) {
        let descriptor = output_type.map(|kind| json!({"type": kind}));
        validate_failure(
            on_error,
            descriptor.as_ref(),
            &at(&path, "onError"),
            "onError",
            issues,
        );
    }
    if let Some(tests) = required(map, "tests", &path, issues) {
        validate_tests(tests, false, &at(&path, "tests"), issues);
    }
}

fn expression_known(
    host: &Value,
    variables: &Value,
    event: Option<&str>,
    own_code: Option<&str>,
) -> Vec<String> {
    let mut known = Vec::new();
    if let Some(event) = event {
        known.extend(event_field_set(host, event));
    }
    if let Some(defs) = variables.as_array() {
        for def in defs {
            if own_code.is_some() && def["code"].as_str() == own_code {
                continue;
            }
            known.extend(definition_leaves(def));
        }
    }
    known.sort();
    known.dedup();
    known
}

fn validate_script(
    spec: &Value,
    host: &Value,
    variables: &Value,
    own_code: Option<&str>,
    issues: &mut Issues,
) {
    let path = vec!["spec".into()];
    let Some(map) = object_keys(
        spec,
        &[
            "inputs",
            "code",
            "outputType",
            "onError",
            "timeoutMs",
            "tests",
        ],
        &path,
        issues,
    ) else {
        return;
    };
    if let Some(inputs) = required(map, "inputs", &path, issues) {
        validate_script_inputs(
            inputs,
            host,
            variables,
            own_code,
            &at(&path, "inputs"),
            issues,
        );
    }
    if let Some(code) = required(map, "code", &path, issues) {
        if let Some(code) = string(code, &at(&path, "code"), issues) {
            length_ok(code, 0, 20000, &at(&path, "code"), issues);
            if !code.contains("function run(input)") {
                issues.push(issue("scriptEntry", at(&path, "code"), json!({})));
            }
        }
    }
    let output_type = required(map, "outputType", &path, issues)
        .and_then(|value| enum_value(value, &OUTPUT_TYPES, &at(&path, "outputType"), issues));
    if let Some(on_error) = required(map, "onError", &path, issues) {
        let descriptor = output_type.map(|kind| json!({"type": kind}));
        validate_failure(
            on_error,
            descriptor.as_ref(),
            &at(&path, "onError"),
            "onError",
            issues,
        );
    }
    if let Some(timeout) = required(map, "timeoutMs", &path, issues) {
        let _ = int_range(timeout, 1, Some(1000), &at(&path, "timeoutMs"), issues);
    }
    if let Some(tests) = required(map, "tests", &path, issues) {
        validate_tests(tests, true, &at(&path, "tests"), issues);
    }
}

fn validate_script_inputs(
    value: &Value,
    host: &Value,
    variables: &Value,
    own_code: Option<&str>,
    path: &[PathItem],
    issues: &mut Issues,
) {
    let Some(inputs) = array_len(value, 1, 20, path, issues) else {
        return;
    };
    let leaves = definition_leaves_all(variables, own_code);
    let input_rule = Regex::new(SCRIPT_INPUT_RULE).expect("static regex");
    let mut names = Vec::new();
    for (index, input) in inputs.iter().enumerate() {
        let input_path = at_index(path, index);
        let Some(input) = object_keys(input, &["name", "ref"], &input_path, issues) else {
            continue;
        };
        if let Some(name) = required(input, "name", &input_path, issues) {
            if let Some(name) = string(name, &at(&input_path, "name"), issues) {
                if !input_rule.is_match(name) {
                    issues.push(issue(
                        "pattern",
                        at(&input_path, "name"),
                        json!({"rule": SCRIPT_INPUT_RULE}),
                    ));
                }
                names.push(name.to_owned());
            }
        }
        if let Some(reference) = required(input, "ref", &input_path, issues) {
            if let Some(reference) = string(reference, &at(&input_path, "ref"), issues) {
                if !field_known(host, reference) && !leaves.iter().any(|leaf| leaf == reference) {
                    issues.push(issue1(
                        "unknownField",
                        at(&input_path, "ref"),
                        "field",
                        json!(reference),
                    ));
                }
            }
        }
    }
    duplicate(&names, path, issues);
}

fn validate_tests(value: &Value, _script: bool, path: &[PathItem], issues: &mut Issues) {
    if value.as_array().is_some_and(|tests| tests.is_empty()) {
        issues.push(issue("testsRequired", path.to_vec(), json!({})));
        return;
    }
    let Some(tests) = array_len(value, 1, 20, path, issues) else {
        return;
    };
    for (index, test) in tests.iter().enumerate() {
        let test_path = at_index(path, index);
        let Some(test) = object_keys(test, &["inputs", "expected"], &test_path, issues) else {
            continue;
        };
        if let Some(inputs) = required(test, "inputs", &test_path, issues) {
            if !inputs.is_object() {
                issues.push(issue(
                    "type",
                    at(&test_path, "inputs"),
                    json!({"expected": "object"}),
                ));
            }
        }
        let _ = required(test, "expected", &test_path, issues);
    }
}

/// Resolve the external value type of a variable definition.
/// Trend variables return a map of their two leaf names to descriptors.
pub fn output_type(def: &Value, host: &Value) -> Result<Value, EngineError> {
    let host_issues = crate::host::validate_host(host);
    if !host_issues.is_empty() {
        return Err(EngineError::input(
            "hostInvalid",
            canonical_json(&json!(host_issues)),
        ));
    }
    let spec = &def["spec"];
    match def["kind"].as_str() {
        Some("aggregate") => match spec["function"].as_str() {
            Some("count" | "sum" | "distinct" | "avg") => Ok(json!({"type": "number"})),
            Some("last" | "max" | "min") => {
                let field = spec["target"].as_str().ok_or_else(|| {
                    EngineError::input("definitionsInvalid", "aggregate has no target")
                })?;
                let mut result = json!({"type": host["fields"][field]["dataType"]});
                if let Some(options) = host["fields"][field].get("options") {
                    result["options"] = options.clone();
                }
                Ok(result)
            }
            Some("top_n") => Ok(json!({"type": "array"})),
            _ => Err(EngineError::input(
                "definitionsInvalid",
                "invalid aggregate function",
            )),
        },
        Some("trend") => Ok(json!({
            "value": {"type": "number"},
            "category": {"type": "enum", "options": ["up", "down", "flat", "insufficient"]}
        })),
        Some("lookup") => {
            let provider = spec["provider"].as_str().ok_or_else(|| {
                EngineError::input("definitionsInvalid", "lookup has no provider")
            })?;
            let definition = &host["providers"][provider];
            resolve_provider_output(&definition["outputType"], &spec["config"])
                .filter(|value| value.is_object())
                .ok_or_else(|| {
                    EngineError::input(
                        "definitionsInvalid",
                        "lookup provider output cannot be resolved",
                    )
                })
        }
        Some("expression" | "script") => {
            let kind = spec["outputType"]
                .as_str()
                .filter(|kind| OUTPUT_TYPES.contains(kind))
                .ok_or_else(|| {
                    EngineError::input("definitionsInvalid", "invalid variable outputType")
                })?;
            Ok(json!({"type": kind}))
        }
        _ => Err(EngineError::input(
            "definitionsInvalid",
            "invalid variable kind",
        )),
    }
}

pub(crate) fn definition_leaves(def: &Value) -> Vec<String> {
    let Some(code) = def["code"].as_str() else {
        return Vec::new();
    };
    if def["kind"] == "trend" {
        vec![format!("{code}.value"), format!("{code}.category")]
    } else if matches!(
        def["kind"].as_str(),
        Some("aggregate" | "lookup" | "expression" | "script")
    ) {
        vec![code.to_owned()]
    } else {
        Vec::new()
    }
}

fn definition_leaves_all(variables: &Value, own_code: Option<&str>) -> Vec<String> {
    let mut leaves: Vec<String> = variables
        .as_array()
        .map(|defs| {
            defs.iter()
                .filter(|def| own_code.is_none() || def["code"].as_str() != own_code)
                .flat_map(definition_leaves)
                .collect()
        })
        .unwrap_or_default();
    leaves.sort();
    leaves.dedup();
    leaves
}

/// Compute the complete event, field and variable dependency set for a definition.
pub fn variable_dependencies(
    def: &Value,
    host: &Value,
    variables: &Value,
) -> Result<Value, EngineError> {
    crate::host::validate_host_checked(host)?;
    let issues = validate_variable_inner(def, host, variables);
    if !issues.is_empty() {
        return Err(EngineError::input(
            "definitionsInvalid",
            canonical_json(&issues),
        ));
    }
    Ok(variable_dependencies_inner(def, host, variables))
}

pub(crate) fn variable_dependencies_inner(def: &Value, host: &Value, variables: &Value) -> Value {
    let mut events = BTreeSet::new();
    let mut fields = BTreeSet::new();
    let mut variables_set = BTreeSet::new();
    match def["kind"].as_str() {
        Some("aggregate" | "trend") => {
            let scope = if def["kind"] == "aggregate" {
                &def["spec"]
            } else {
                &def["spec"]["scope"]
            };
            let event_names: Vec<String> = scope["events"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            events.extend(event_names.iter().cloned());
            for key in ["groupBy", "target"] {
                if let Some(field) = scope[key].as_str() {
                    fields.insert(field.to_owned());
                }
            }
            if let Some(group_by) = scope["groupBy"].as_array() {
                fields.extend(group_by.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            if !scope["precondition"].is_null() {
                let (catalog, _) = scope_catalog(host, &event_names);
                if let Ok(referenced) =
                    axc_eval::condition_fields(&scope["precondition"], &catalog, false)
                {
                    fields.extend(referenced);
                }
            }
        }
        Some("lookup") => {
            if let Some(key) = def["spec"]["key"].as_str() {
                fields.insert(key.to_owned());
            }
        }
        Some("expression") => {
            let event = def["spec"]["event"].as_str();
            if let Some(event) = event {
                events.insert(event.to_owned());
            }
            let known = expression_known(host, variables, event, None);
            if let Ok(references) = crate::cel::expression_references(
                def["spec"]["expression"].as_str().unwrap_or_default(),
                host,
                &known,
            ) {
                classify_references(
                    &references,
                    host,
                    variables,
                    &mut fields,
                    &mut variables_set,
                );
            }
        }
        Some("script") => {
            if let Some(inputs) = def["spec"]["inputs"].as_array() {
                let references = inputs
                    .iter()
                    .filter_map(|input| input["ref"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>();
                classify_references(
                    &references,
                    host,
                    variables,
                    &mut fields,
                    &mut variables_set,
                );
            }
        }
        _ => {}
    }
    json!({
        "events": events.into_iter().collect::<Vec<_>>(),
        "fields": fields.into_iter().collect::<Vec<_>>(),
        "variables": variables_set.into_iter().collect::<Vec<_>>()
    })
}

fn classify_references(
    references: &[String],
    host: &Value,
    variables: &Value,
    fields: &mut BTreeSet<String>,
    variables_set: &mut BTreeSet<String>,
) {
    let mut leaves = BTreeMap::<String, String>::new();
    if let Some(defs) = variables.as_array() {
        for def in defs {
            if let Some(code) = def["code"].as_str() {
                for leaf in definition_leaves(def) {
                    leaves.insert(leaf, code.to_owned());
                }
            }
        }
    }
    for reference in references {
        if let Some(code) = leaves.get(reference) {
            variables_set.insert(code.clone());
        } else if field_known(host, reference) {
            fields.insert(reference.clone());
        }
    }
}

/// Compute a strategy's fields and variable leaves using the same catalog as execution.
pub fn strategy_dependencies(
    strategy: &Value,
    host: &Value,
    variables: &Value,
) -> Result<Value, EngineError> {
    let context = crate::Context::new(host, variables)?;
    if strategy["event"].as_str().is_none() {
        return Err(EngineError::input(
            "setInvalid",
            "strategy.event must be a string",
        ));
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        strategy_dependencies_inner(strategy, &context)
    }))
    .map_err(|_| EngineError::input("setInvalid", "strategy dependency panic"))?
}

fn strategy_dependencies_inner(
    strategy: &Value,
    context: &crate::Context,
) -> Result<Value, EngineError> {
    let event = strategy["event"]
        .as_str()
        .expect("strategy event checked by the public wrapper");
    let host = &context.host;
    let variables = &Value::Array(context.variables.clone());
    let catalog = crate::host::build_catalog_inner(host, variables, event, &[]);
    let mut references = Vec::new();
    match strategy["mode"].as_str() {
        Some("normal") => {
            if !strategy["condition"].is_null() {
                references.extend(
                    axc_eval::condition_fields(&strategy["condition"], &catalog, false)
                        .map_err(|error| EngineError::input("setInvalid", error.to_string()))?,
                );
            }
            if !strategy["plugin"].is_null() {
                references.extend(
                    axc_eval::plugin_fields(&strategy["plugin"], &catalog)
                        .map_err(|error| EngineError::input("setInvalid", error.to_string()))?,
                );
            }
        }
        Some("branches") => {
            let branches = strategy["branches"]
                .as_array()
                .ok_or_else(|| EngineError::input("setInvalid", "branches must be an array"))?;
            for branch in branches {
                references.extend(
                    axc_eval::condition_fields(&branch["condition"], &catalog, false)
                        .map_err(|error| EngineError::input("setInvalid", error.to_string()))?,
                );
            }
        }
        _ => {}
    }
    references.retain(|name| name != "engine.hit_strategies");
    let mut fields = BTreeSet::new();
    let mut variables_set = BTreeSet::new();
    classify_references(
        &references,
        host,
        variables,
        &mut fields,
        &mut variables_set,
    );
    Ok(
        json!({"fields": fields.into_iter().collect::<Vec<_>>(), "variables": variables_set.into_iter().collect::<Vec<_>>() }),
    )
}

/// JSON Schema (2020-12) for a complete saved variable definition.
pub fn variable_json_schema(host: &Value) -> Result<Value, EngineError> {
    crate::host::validate_host_checked(host)?;
    Ok(schema::variable_schema(host))
}

#[cfg(test)]
mod leaf_name_tests {
    use super::*;

    #[test]
    fn definition_leaves_split_only_trends() {
        assert_eq!(
            definition_leaves(&json!({"code":"count","kind":"aggregate"})),
            vec!["count"]
        );
        assert_eq!(
            definition_leaves(&json!({"code":"trend","kind":"trend"})),
            vec!["trend.value", "trend.category"]
        );
        assert!(definition_leaves(&json!({"code":"x","kind":"other"})).is_empty());
    }
}

#[cfg(test)]
mod provider_output_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_output_resolution_uses_mapping_then_default() {
        let output =
            json!({"byConfigKey":"kind","map":{"a":{"type":"number"}},"default":{"type":"string"}});
        assert_eq!(
            resolve_provider_output(&output, &json!({"kind":"a"})),
            Some(json!({"type":"number"}))
        );
        assert_eq!(
            resolve_provider_output(&output, &json!({"kind":"b"})),
            Some(json!({"type":"string"}))
        );
        assert_eq!(
            resolve_provider_output(
                &json!({"byConfigKey":"kind","map":{}}),
                &json!({"kind":"b"})
            ),
            None
        );
        assert_eq!(
            resolve_provider_output(&json!({"type":"boolean"}), &json!({})),
            Some(json!({"type":"boolean"}))
        );
    }
}
#[cfg(test)]
mod tests;

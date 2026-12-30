//! Host catalog validation, event availability and AxcEval catalog assembly.
use crate::protocol::{
    CEL_RESERVED, EngineError, TIME_UNITS, canonical_json, integer, issue, issue1, parse_rfc3339,
    sort_issues, unit_seconds,
};
use crate::variable::{output_type, variable_dependencies_inner};
use axc_eval::PathItem;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const DATA_TYPES: [&str; 7] = [
    "string", "number", "boolean", "date", "datetime", "enum", "array",
];
pub(crate) const AGGREGATIONS: [&str; 8] = [
    "count", "sum", "distinct", "last", "top_n", "max", "min", "avg",
];
pub(crate) const NATURAL_UNITS: [&str; 6] = ["hour", "day", "week", "month", "quarter", "year"];
const FIELD_RULE: &str = r"^[A-Za-z_][A-Za-z0-9_]*$";

type Issues = Vec<Value>;

pub(crate) fn at(path: &[PathItem], key: &str) -> Vec<PathItem> {
    let mut result = path.to_vec();
    result.push(PathItem::Key(key.to_owned()));
    result
}
pub(crate) fn at_index(path: &[PathItem], index: usize) -> Vec<PathItem> {
    let mut result = path.to_vec();
    result.push(PathItem::Index(index));
    result
}
pub(crate) fn object_keys<'a>(
    value: &'a Value,
    allowed: &[&str],
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a Map<String, Value>> {
    let map = value.as_object().or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "object"})));
        None
    })?;
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            issues.push(issue1("unknownKey", at(path, key), "key", json!(key)));
        }
    }
    Some(map)
}
pub(crate) fn any_object<'a>(
    value: &'a Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a Map<String, Value>> {
    value.as_object().or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "object"})));
        None
    })
}
pub(crate) fn required<'a>(
    map: &'a Map<String, Value>,
    key: &str,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a Value> {
    map.get(key).or_else(|| {
        issues.push(issue("required", at(path, key), json!({})));
        None
    })
}
pub(crate) fn string<'a>(
    value: &'a Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a str> {
    value.as_str().or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "string"})));
        None
    })
}
pub(crate) fn boolean(value: &Value, path: &[PathItem], issues: &mut Issues) -> Option<bool> {
    value.as_bool().or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "boolean"})));
        None
    })
}
pub(crate) fn int_value(value: &Value, path: &[PathItem], issues: &mut Issues) -> Option<i64> {
    integer(value).or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "integer"})));
        None
    })
}
pub(crate) fn int_range(
    value: &Value,
    min: i64,
    max: Option<i64>,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<i64> {
    let n = int_value(value, path, issues)?;
    if n < min || max.is_some_and(|max| n > max) {
        issues.push(issue(
            "outOfRange",
            path.to_vec(),
            json!({"min": min, "max": max}),
        ));
        return None;
    }
    Some(n)
}
pub(crate) fn array<'a>(
    value: &'a Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a Vec<Value>> {
    value.as_array().or_else(|| {
        issues.push(issue("type", path.to_vec(), json!({"expected": "array"})));
        None
    })
}
pub(crate) fn array_len<'a>(
    value: &'a Value,
    min: usize,
    max: usize,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a Vec<Value>> {
    let values = array(value, path, issues)?;
    if values.len() < min || values.len() > max {
        issues.push(issue(
            "outOfRange",
            path.to_vec(),
            json!({"min": min, "max": max}),
        ));
    }
    Some(values)
}
pub(crate) fn enum_value<'a>(
    value: &'a Value,
    choices: &[&str],
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a str> {
    let text = string(value, path, issues)?;
    if choices.contains(&text) {
        Some(text)
    } else {
        issues.push(issue(
            "type",
            path.to_vec(),
            json!({"expected": choices.join("|")}),
        ));
        None
    }
}
pub(crate) fn length_ok(
    text: &str,
    min: usize,
    max: usize,
    path: &[PathItem],
    issues: &mut Issues,
) {
    let count = text.chars().count();
    if count < min {
        issues.push(issue("required", path.to_vec(), json!({})));
    } else if count > max {
        issues.push(issue1("tooLong", path.to_vec(), "max", json!(max)));
    }
}
pub(crate) fn duplicate(values: &[String], path: &[PathItem], issues: &mut Issues) {
    let mut seen = BTreeSet::new();
    let mut reported = BTreeSet::new();
    for value in values {
        if !seen.insert(value) && reported.insert(value.clone()) {
            issues.push(issue1("duplicate", path.to_vec(), "value", json!(value)));
        }
    }
}
pub(crate) fn strings(value: &Value, path: &[PathItem], issues: &mut Issues) -> Vec<String> {
    let Some(values) = array(value, path, issues) else {
        return Vec::new();
    };
    let mut result = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        if let Some(text) = string(value, &at_index(path, index), issues) {
            result.push(text.to_owned());
        }
    }
    result
}
pub(crate) fn data_type(value: &Value, path: &[PathItem], issues: &mut Issues) -> Option<String> {
    let name = enum_value(value, &DATA_TYPES, path, issues)?;
    if name == "enum" {
        return Some(name.to_owned());
    }
    Some(name.to_owned())
}

/// Validate the data type descriptor used by fields, aggregations and providers.
pub(crate) fn validate_type_descriptor(
    value: &Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<String> {
    let map = object_keys(value, &["type", "options"], path, issues)?;
    let name = data_type(
        required(map, "type", path, issues)?,
        &at(path, "type"),
        issues,
    )?;
    if let Some(options) = map.get("options") {
        let values = strings(options, &at(path, "options"), issues);
        if values.iter().any(|s| s.is_empty()) {
            issues.push(issue("required", at(path, "options"), json!({})));
        }
        duplicate(&values, &at(path, "options"), issues);
    } else if name == "enum" {
        issues.push(issue("required", at(path, "options"), json!({})));
    }
    Some(name)
}
pub(crate) fn type_descriptor_valid(value: &Value, expected: &str) -> bool {
    match expected {
        "string" | "enum" | "date" | "datetime" => value.is_string(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        // v1 arrays are string arrays.
        "array" => value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string)),
        _ => false,
    }
}
pub(crate) fn descriptor_value_valid(value: &Value, descriptor: &Value) -> bool {
    let Some(expected) = descriptor["type"].as_str() else {
        return false;
    };
    if !type_descriptor_valid(value, expected) {
        return false;
    }
    match expected {
        "enum" => value.as_str().is_some_and(|text| {
            descriptor["options"]
                .as_array()
                .is_some_and(|options| options.iter().any(|option| option.as_str() == Some(text)))
        }),
        "date" => value.as_str().is_some_and(|text| {
            Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}$")
                .expect("static regex")
                .is_match(text)
                && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
        }),
        "datetime" => value
            .as_str()
            .is_some_and(|text| parse_rfc3339(text).is_some()),
        _ => true,
    }
}
pub(crate) fn field_known(host: &Value, name: &str) -> bool {
    host["fields"]
        .as_object()
        .is_some_and(|fields| fields.contains_key(name))
}
pub(crate) fn field_catalog_entry(host: &Value, name: &str) -> Value {
    let field = &host["fields"][name];
    let mut result = json!({"name": name, "label": field["label"], "dataType": field["dataType"], "valueSources": ["value", "field"]});
    if field["dataType"] == "enum" {
        if let Some(options) = field["options"].as_array() {
            result["values"] = Value::Array(
                options
                    .iter()
                    .map(|option| json!({"value": option, "label": option}))
                    .collect(),
            );
        }
    }
    result
}
pub(crate) fn field_catalog(host: &Value, names: &[String]) -> Value {
    json!({"fields": names.iter().filter(|name| field_known(host, name)).map(|name| field_catalog_entry(host, name)).collect::<Vec<_>>()})
}
pub(crate) fn event_field_set(host: &Value, event: &str) -> BTreeSet<String> {
    host["events"][event]["fields"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
pub(crate) fn shared_event_fields(host: &Value, events: &[String]) -> BTreeSet<String> {
    let mut sets = events.iter().map(|event| event_field_set(host, event));
    let Some(mut shared) = sets.next() else {
        return BTreeSet::new();
    };
    for set in sets {
        shared.retain(|field| set.contains(field));
    }
    shared
}

fn validate_duration(value: &Value, path: &[PathItem], issues: &mut Issues) -> Option<f64> {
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
    unit_seconds(unit).map(|seconds| seconds * count as f64)
}

pub(crate) fn unit_value<'a>(
    value: &'a Value,
    path: &[PathItem],
    issues: &mut Issues,
) -> Option<&'a str> {
    let text = string(value, path, issues)?;
    if TIME_UNITS.contains(&text) {
        Some(text)
    } else {
        issues.push(issue1("unknownUnit", path.to_vec(), "value", json!(text)));
        None
    }
}

/// Return all host-directory issues, sorted according to the protocol.
pub fn validate_host(host: &Value) -> Vec<Value> {
    let mut issues = Vec::new();
    let Some(map) = object_keys(
        host,
        &[
            "protocolVersion",
            "timezone",
            "fields",
            "events",
            "aggregations",
            "providers",
            "expression",
            "channels",
            "decisionLevels",
            "labelRule",
        ],
        &[],
        &mut issues,
    ) else {
        sort_issues(&mut issues);
        return issues;
    };

    if let Some(version) = required(map, "protocolVersion", &[], &mut issues) {
        let path = vec!["protocolVersion".into()];
        if int_value(version, &path, &mut issues).is_some_and(|value| value != 1) {
            // A fixed protocol version is a type/protocol mismatch, not a numeric range.
            issues.push(issue("type", path, json!({"expected": "integer"})));
        }
    }
    if let Some(timezone) = required(map, "timezone", &[], &mut issues) {
        if let Some(timezone) = string(timezone, &["timezone".into()], &mut issues) {
            if timezone.parse::<chrono_tz::Tz>().is_err() {
                issues.push(issue(
                    "type",
                    vec!["timezone".into()],
                    json!({"expected": "IANA timezone"}),
                ));
            }
        }
    }
    if let Some(fields) = required(map, "fields", &[], &mut issues) {
        validate_fields(fields, &mut issues);
    }
    if let Some(events) = required(map, "events", &[], &mut issues) {
        validate_events(host, events, &mut issues);
    }
    if let Some(aggregations) = required(map, "aggregations", &[], &mut issues) {
        validate_aggregations(aggregations, &mut issues);
    }
    if let Some(providers) = required(map, "providers", &[], &mut issues) {
        validate_providers(providers, &mut issues);
    }
    if let Some(expression) = required(map, "expression", &[], &mut issues) {
        validate_expression(expression, &mut issues);
    }
    if let Some(channels) = required(map, "channels", &[], &mut issues) {
        validate_channels(channels, &mut issues);
    }
    if let Some(levels) = required(map, "decisionLevels", &[], &mut issues) {
        validate_levels(levels, &mut issues);
    }
    if let Some(rule) = required(map, "labelRule", &[], &mut issues) {
        validate_label_rule(rule, &mut issues);
    }
    sort_issues(&mut issues);
    issues
}

fn validate_fields(fields: &Value, issues: &mut Issues) {
    let path = vec!["fields".into()];
    let Some(fields) = any_object(fields, &path, issues) else {
        return;
    };
    let mut names: Vec<_> = fields.keys().cloned().collect();
    names.sort();
    for name in &names {
        validate_field_name(name, &at(&path, name), issues);
    }
    for (index, left) in names.iter().enumerate() {
        for right in &names[index + 1..] {
            if right.starts_with(&format!("{left}.")) {
                issues.push(issue(
                    "namePrefixConflict",
                    at(&path, right),
                    json!({"name": left, "other": right}),
                ));
            }
        }
    }
    for name in names {
        let field_path = at(&path, &name);
        let Some(field) = object_keys(
            &fields[&name],
            &["label", "dataType", "options"],
            &field_path,
            issues,
        ) else {
            continue;
        };
        if let Some(label) = required(field, "label", &field_path, issues) {
            let _ = string(label, &at(&field_path, "label"), issues);
        }
        if let Some(data_type) = required(field, "dataType", &field_path, issues) {
            if let Some(kind) =
                crate::host::data_type(data_type, &at(&field_path, "dataType"), issues)
            {
                match field.get("options") {
                    Some(options) => {
                        let option_path = at(&field_path, "options");
                        let values = strings(options, &option_path, issues);
                        duplicate(&values, &option_path, issues);
                    }
                    None if kind == "enum" => {
                        issues.push(issue("required", at(&field_path, "options"), json!({})));
                    }
                    None => {}
                }
            }
        }
    }
}

fn validate_field_name(name: &str, path: &[PathItem], issues: &mut Issues) {
    if name.chars().count() > 64 {
        issues.push(issue1("tooLong", path.to_vec(), "max", json!(64)));
    }
    if name.starts_with("engine.") || name.starts_with("plugin.") {
        issues.push(issue1(
            "reservedPrefix",
            path.to_vec(),
            "value",
            json!(name),
        ));
    }
    let identifier = Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("static regex");
    let mut invalid_segment = false;
    let mut reserved_segment = false;
    for segment in name.split('.') {
        if CEL_RESERVED.contains(&segment) {
            issues.push(issue1(
                "reservedWord",
                path.to_vec(),
                "value",
                json!(segment),
            ));
            reserved_segment = true;
        } else if !identifier.is_match(segment) {
            invalid_segment = true;
        }
    }
    if invalid_segment && !reserved_segment {
        issues.push(issue("pattern", path.to_vec(), json!({"rule": FIELD_RULE})));
    }
}

fn validate_events(host: &Value, events: &Value, issues: &mut Issues) {
    let path = vec!["events".into()];
    let Some(events) = any_object(events, &path, issues) else {
        return;
    };
    for (code, event) in events {
        let event_path = at(&path, code);
        let Some(event) = object_keys(event, &["label", "fields"], &event_path, issues) else {
            continue;
        };
        if let Some(label) = required(event, "label", &event_path, issues) {
            let _ = string(label, &at(&event_path, "label"), issues);
        }
        if let Some(fields) = required(event, "fields", &event_path, issues) {
            let field_path = at(&event_path, "fields");
            let fields = strings(fields, &field_path, issues);
            for (index, field) in fields.iter().enumerate() {
                if !field_known(host, field) {
                    issues.push(issue1(
                        "unknownField",
                        at_index(&field_path, index),
                        "field",
                        json!(field),
                    ));
                }
            }
            duplicate(&fields, &field_path, issues);
        }
    }
}

fn validate_aggregations(aggregations: &Value, issues: &mut Issues) {
    let path = vec!["aggregations".into()];
    let Some(aggregations) = any_object(aggregations, &path, issues) else {
        return;
    };
    for (name, aggregation) in aggregations {
        let aggregation_path = at(&path, name);
        if !AGGREGATIONS.contains(&name.as_str()) {
            issues.push(issue1(
                "unknownAggregation",
                aggregation_path.clone(),
                "value",
                json!(name),
            ));
            continue;
        }
        let Some(aggregation) = object_keys(
            aggregation,
            &["label", "targetTypes", "unbounded", "output", "topN"],
            &aggregation_path,
            issues,
        ) else {
            continue;
        };
        if let Some(label) = required(aggregation, "label", &aggregation_path, issues) {
            let _ = string(label, &at(&aggregation_path, "label"), issues);
        }
        if let Some(target_types) = aggregation.get("targetTypes") {
            let target_path = at(&aggregation_path, "targetTypes");
            if name == "count" {
                if !target_types.is_null() {
                    issues.push(issue1("targetType", target_path, "expected", json!("null")));
                }
            } else if let Some(values) = array(target_types, &target_path, issues) {
                let allowed: &[&str] = if name == "sum" || name == "avg" {
                    &["number"]
                } else if name == "max" || name == "min" {
                    &["number", "date", "datetime"]
                } else if name == "distinct" || name == "last" {
                    &["string", "number", "boolean", "date", "datetime", "enum"]
                } else {
                    &["string", "boolean", "date", "datetime", "enum"]
                };
                let mut names = Vec::new();
                let mut invalid = false;
                for (index, value) in values.iter().enumerate() {
                    let item_path = at_index(&target_path, index);
                    if let Some(kind) = data_type(value, &item_path, issues) {
                        invalid |= !allowed.contains(&kind.as_str());
                        names.push(kind);
                    } else {
                        invalid = true;
                    }
                }
                if (name == "sum" || name == "avg") && names != ["number"] {
                    invalid = true;
                }
                if invalid {
                    issues.push(issue1(
                        "targetType",
                        target_path.clone(),
                        "expected",
                        json!(allowed.join("|")),
                    ));
                }
                duplicate(&names, &target_path, issues);
            }
        } else {
            issues.push(issue(
                "required",
                at(&aggregation_path, "targetTypes"),
                json!({}),
            ));
        }
        if let Some(unbounded) = required(aggregation, "unbounded", &aggregation_path, issues) {
            let _ = boolean(unbounded, &at(&aggregation_path, "unbounded"), issues);
        }
        if let Some(output) = required(aggregation, "output", &aggregation_path, issues) {
            let _ = enum_value(
                output,
                &["number", "target", "array"],
                &at(&aggregation_path, "output"),
                issues,
            );
        }
        if let Some(top_n) = aggregation.get("topN") {
            let top_n_path = at(&aggregation_path, "topN");
            if name != "top_n" {
                issues.push(issue1("unknownKey", top_n_path, "key", json!("topN")));
                continue;
            }
            let Some(top_n) = object_keys(top_n, &["min", "max"], &top_n_path, issues) else {
                continue;
            };
            let min = required(top_n, "min", &top_n_path, issues)
                .and_then(|value| int_range(value, 1, None, &at(&top_n_path, "min"), issues));
            let max = required(top_n, "max", &top_n_path, issues)
                .and_then(|value| int_range(value, 1, None, &at(&top_n_path, "max"), issues));
            if let (Some(min), Some(max)) = (min, max)
                && min > max
            {
                issues.push(issue(
                    "outOfRange",
                    top_n_path,
                    json!({"min": min, "max": max}),
                ));
            }
        } else if name == "top_n" {
            issues.push(issue("required", at(&aggregation_path, "topN"), json!({})));
        }
    }
}

fn validate_providers(providers: &Value, issues: &mut Issues) {
    let path = vec!["providers".into()];
    let Some(providers) = any_object(providers, &path, issues) else {
        return;
    };
    for (name, provider) in providers {
        let provider_path = at(&path, name);
        let Some(provider) = object_keys(
            provider,
            &["label", "config", "outputType"],
            &provider_path,
            issues,
        ) else {
            continue;
        };
        if let Some(label) = required(provider, "label", &provider_path, issues) {
            let _ = string(label, &at(&provider_path, "label"), issues);
        }
        if let Some(config) = required(provider, "config", &provider_path, issues) {
            validate_provider_config(config, &at(&provider_path, "config"), issues);
        }
        if let Some(output_type) = required(provider, "outputType", &provider_path, issues) {
            validate_provider_output(
                output_type,
                provider.get("config"),
                name,
                &at(&provider_path, "outputType"),
                issues,
            );
        }
    }
}

fn validate_provider_config(config: &Value, path: &[PathItem], issues: &mut Issues) {
    let Some(config) = array(config, path, issues) else {
        return;
    };
    let mut names = Vec::new();
    for (index, item) in config.iter().enumerate() {
        let item_path = at_index(path, index);
        let Some(item) = object_keys(item, &["key", "label", "options"], &item_path, issues) else {
            continue;
        };
        if let Some(key) = required(item, "key", &item_path, issues) {
            if let Some(key) = string(key, &at(&item_path, "key"), issues) {
                names.push(key.to_owned());
            }
        }
        if let Some(label) = required(item, "label", &item_path, issues) {
            let _ = string(label, &at(&item_path, "label"), issues);
        }
        if let Some(options) = required(item, "options", &item_path, issues) {
            let option_path = at(&item_path, "options");
            if let Some(values) = array(options, &option_path, issues) {
                if values.is_empty() {
                    issues.push(issue(
                        "outOfRange",
                        option_path.clone(),
                        json!({"min": 1, "max": null}),
                    ));
                }
            }
            let values = strings(options, &option_path, issues);
            duplicate(&values, &option_path, issues);
        }
    }
    duplicate(&names, path, issues);
}

fn validate_provider_output(
    value: &Value,
    config: Option<&Value>,
    provider: &str,
    path: &[PathItem],
    issues: &mut Issues,
) {
    if let Some(map) = value.as_object() {
        if !map.contains_key("byConfigKey") {
            let _ = validate_type_descriptor(value, path, issues);
            return;
        }
        let map = object_keys(value, &["byConfigKey", "map", "default"], path, issues)
            .expect("provider output object checked");
        let by_key = required(map, "byConfigKey", path, issues)
            .and_then(|value| string(value, &at(path, "byConfigKey"), issues));
        if let Some(by_key) = by_key {
            let exists = config.and_then(Value::as_array).is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["key"].as_str() == Some(by_key))
            });
            if !exists {
                issues.push(issue1(
                    "providerConfig",
                    at(path, "byConfigKey"),
                    "key",
                    json!(by_key),
                ));
            }
        }
        if let Some(map_values) = required(map, "map", path, issues) {
            if let Some(map_values) = any_object(map_values, &at(path, "map"), issues) {
                for (option, descriptor) in map_values {
                    let _ =
                        validate_type_descriptor(descriptor, &at(&at(path, "map"), option), issues);
                }
            }
        }
        if let Some(default) = required(map, "default", path, issues) {
            let _ = validate_type_descriptor(default, &at(path, "default"), issues);
        }
        let _ = provider;
    } else {
        let _ = validate_type_descriptor(value, path, issues);
    }
}

fn validate_expression(expression: &Value, issues: &mut Issues) {
    let path = vec!["expression".into()];
    let Some(expression) = object_keys(expression, &["functions", "methods"], &path, issues) else {
        return;
    };
    for key in ["functions", "methods"] {
        if let Some(values) = required(expression, key, &path, issues) {
            let key_path = at(&path, key);
            let values = strings(values, &key_path, issues);
            duplicate(&values, &key_path, issues);
        }
    }
}

fn validate_channels(channels: &Value, issues: &mut Issues) {
    let path = vec!["channels".into()];
    let Some(channels) = array(channels, &path, issues) else {
        return;
    };
    let mut ids = Vec::new();
    for (index, channel) in channels.iter().enumerate() {
        let channel_path = at_index(&path, index);
        let Some(channel) = object_keys(channel, &["id", "label", "lag"], &channel_path, issues)
        else {
            continue;
        };
        if let Some(id) = required(channel, "id", &channel_path, issues) {
            if let Some(id) = string(id, &at(&channel_path, "id"), issues) {
                ids.push(id.to_owned());
            }
        }
        if let Some(label) = required(channel, "label", &channel_path, issues) {
            let _ = string(label, &at(&channel_path, "label"), issues);
        }
        if let Some(lag) = required(channel, "lag", &channel_path, issues) {
            let _ = validate_duration(lag, &at(&channel_path, "lag"), issues);
        }
    }
    duplicate(&ids, &path, issues);
}

fn validate_levels(levels: &Value, issues: &mut Issues) {
    let path = vec!["decisionLevels".into()];
    let Some(levels) = array(levels, &path, issues) else {
        return;
    };
    let regex = Regex::new(r"^[A-Z][A-Z0-9_]*$").expect("static regex");
    let mut ids = Vec::new();
    for (index, level) in levels.iter().enumerate() {
        let level_path = at_index(&path, index);
        let Some(level) = object_keys(level, &["id", "label"], &level_path, issues) else {
            continue;
        };
        if let Some(id) = required(level, "id", &level_path, issues) {
            if let Some(id) = string(id, &at(&level_path, "id"), issues) {
                if !regex.is_match(id) {
                    issues.push(issue(
                        "pattern",
                        at(&level_path, "id"),
                        json!({"rule": "^[A-Z][A-Z0-9_]*$"}),
                    ));
                }
                ids.push(id.to_owned());
            }
        }
        if let Some(label) = required(level, "label", &level_path, issues) {
            let _ = string(label, &at(&level_path, "label"), issues);
        }
    }
    duplicate(&ids, &path, issues);
}

fn validate_label_rule(rule: &Value, issues: &mut Issues) {
    let path = vec!["labelRule".into()];
    let Some(rule) = object_keys(rule, &["pattern", "maxLength", "maxCount"], &path, issues) else {
        return;
    };
    if let Some(pattern) = required(rule, "pattern", &path, issues) {
        if let Some(pattern) = string(pattern, &at(&path, "pattern"), issues) {
            if Regex::new(pattern).is_err() {
                issues.push(issue1(
                    "pattern",
                    at(&path, "pattern"),
                    "rule",
                    json!(pattern),
                ));
            }
        }
    }
    for key in ["maxLength", "maxCount"] {
        if let Some(value) = required(rule, key, &path, issues) {
            let _ = int_range(value, 0, None, &at(&path, key), issues);
        }
    }
}

pub(crate) fn validate_host_checked(host: &Value) -> Result<(), EngineError> {
    let host_issues = validate_host(host);
    if host_issues.is_empty() {
        Ok(())
    } else {
        Err(EngineError::input(
            "hostInvalid",
            canonical_json(&json!(host_issues)),
        ))
    }
}

/// Validate all inputs needed to construct a [`crate::Context`].
pub fn validate_context(host: &Value, variables: &Value) -> Result<crate::Context, EngineError> {
    validate_host_checked(host)?;
    let Some(definitions) = variables.as_array() else {
        return Err(EngineError::input(
            "definitionsInvalid",
            "variables must be an array",
        ));
    };
    let mut issues = Vec::new();
    let mut codes = BTreeSet::new();
    for def in definitions {
        if let Some(code) = def["code"].as_str() {
            if !codes.insert(code) {
                issues.push(crate::issue1(
                    "duplicate",
                    vec!["code".into()],
                    "value",
                    def["code"].clone(),
                ));
            }
        }
        let others = Value::Array(
            definitions
                .iter()
                .filter(|other| other["code"] != def["code"])
                .cloned()
                .collect(),
        );
        issues.extend(crate::variable::validate_variable_inner(def, host, &others));
    }
    if issues.is_empty() {
        issues.extend(detect_dependency_cycles(host, variables));
    }
    if !issues.is_empty() {
        sort_issues(&mut issues);
        return Err(EngineError::input(
            "definitionsInvalid",
            canonical_json(&json!(issues)),
        ));
    }
    let defs = definitions
        .iter()
        .filter_map(|def| {
            def["code"]
                .as_str()
                .map(|code| (code.to_owned(), def.clone()))
        })
        .collect();
    Ok(crate::Context {
        host: host.clone(),
        variables: definitions.to_vec(),
        defs,
    })
}

/// Build the catalog for one event after validating the complete saved context.
pub fn build_catalog(
    host: &Value,
    variables: &Value,
    event_code: &str,
    earlier_strategies: &[String],
) -> Result<Value, EngineError> {
    let context = crate::Context::new(host, variables)?;
    Ok(build_catalog_inner(
        &context.host,
        &Value::Array(context.variables.clone()),
        event_code,
        earlier_strategies,
    ))
}

pub(crate) fn build_catalog_inner(
    host: &Value,
    variables: &Value,
    event_code: &str,
    earlier_strategies: &[String],
) -> Value {
    let event_fields = host["events"][event_code]["fields"]
        .as_array()
        .map(|fields| {
            fields
                .iter()
                .filter_map(Value::as_str)
                .filter(|name| field_known(host, name))
                .map(|name| field_catalog_entry(host, name))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut fields: Vec<Value> = event_fields;
    if let Some(definitions) = variables.as_array() {
        for def in definitions {
            let Some(code) = def["code"].as_str() else {
                continue;
            };
            if !available_inner(host, variables, def, event_code, &mut BTreeSet::new()) {
                continue;
            }
            match def["kind"].as_str() {
                Some("trend") => {
                    fields.push(json!({"name": format!("{code}.value"), "label": format!("{code}.value"), "dataType": "number", "valueSources": ["value", "field"]}));
                    let categories = ["up", "down", "flat", "insufficient"]
                        .iter()
                        .map(|value| json!({"value": value, "label": value}))
                        .collect::<Vec<_>>();
                    fields.push(json!({"name": format!("{code}.category"), "label": format!("{code}.category"), "dataType": "enum", "values": categories, "valueSources": ["value", "field"]}));
                }
                _ => {
                    if let Ok(descriptor) = output_type(def, host) {
                        let mut field = json!({"name": code, "label": def["name"], "dataType": descriptor["type"], "valueSources": ["value", "field"]});
                        if let Some(values) = descriptor.get("options").and_then(Value::as_array) {
                            field["values"] = Value::Array(
                                values
                                    .iter()
                                    .map(|value| json!({"value": value, "label": value}))
                                    .collect(),
                            );
                        }
                        fields.push(field);
                    }
                }
            }
        }
    }
    fields.push(json!({
        "name": "engine.hit_strategies", "label": "engine.hit_strategies", "dataType": "array",
        "values": earlier_strategies.iter().map(|code| json!({"value": code, "label": code})).collect::<Vec<_>>()
    }));
    json!({"fields": fields})
}

/// Test whether a saved variable can be referenced on a particular event type.
pub fn variable_available(host: &Value, variables: &Value, code: &str, event: &str) -> bool {
    let Some(def) = variables
        .as_array()
        .and_then(|defs| defs.iter().find(|def| def["code"].as_str() == Some(code)))
    else {
        return false;
    };
    // Public editor callbacks must remain total even for partially edited definitions.
    if !crate::variable::validate_variable_inner(def, host, variables).is_empty() {
        return false;
    }
    if !host["events"]
        .as_object()
        .is_some_and(|events| events.contains_key(event))
    {
        return false;
    }
    available_inner(host, variables, def, event, &mut BTreeSet::new())
}

fn available_inner(
    host: &Value,
    variables: &Value,
    def: &Value,
    event: &str,
    visiting: &mut BTreeSet<String>,
) -> bool {
    let Some(code) = def["code"].as_str() else {
        return false;
    };
    if !visiting.insert(code.to_owned()) {
        return false;
    }
    let result = (|| {
        let event_fields = event_field_set(host, event);
        match def["kind"].as_str() {
            Some("aggregate" | "trend") => {
                let scope = if def["kind"] == "aggregate" {
                    &def["spec"]
                } else {
                    &def["spec"]["scope"]
                };
                scope["groupBy"].as_array().is_some_and(|fields| {
                    fields
                        .iter()
                        .filter_map(Value::as_str)
                        .all(|field| event_fields.contains(field))
                })
            }
            Some("lookup") => def["spec"]["key"]
                .as_str()
                .is_some_and(|field| event_fields.contains(field)),
            Some("expression") => {
                if let Some(required_event) = def["spec"]["event"].as_str() {
                    if required_event != event {
                        return false;
                    }
                }
                let deps = variable_dependencies_inner(def, host, variables);
                dependencies_available(host, variables, &deps, event, visiting)
            }
            Some("script") => {
                let deps = variable_dependencies_inner(def, host, variables);
                dependencies_available(host, variables, &deps, event, visiting)
            }
            _ => false,
        }
    })();
    visiting.remove(code);
    result
}

fn dependencies_available(
    host: &Value,
    variables: &Value,
    deps: &Value,
    event: &str,
    visiting: &mut BTreeSet<String>,
) -> bool {
    let event_fields = event_field_set(host, event);
    let fields_ok = deps["fields"].as_array().is_some_and(|fields| {
        fields
            .iter()
            .filter_map(Value::as_str)
            .all(|field| event_fields.contains(field))
    });
    let variables_ok = deps["variables"].as_array().is_some_and(|dependencies| {
        dependencies
            .iter()
            .filter_map(Value::as_str)
            .all(|dependency| {
                variables.as_array().is_some_and(|defs| {
                    defs.iter()
                        .find(|def| def["code"].as_str() == Some(dependency))
                        .is_some_and(|dep| available_inner(host, variables, dep, event, visiting))
                })
            })
    });
    fields_ok && variables_ok
}

pub(crate) fn max_lag_limit(def: &Value) -> Option<f64> {
    match def["kind"].as_str()? {
        "aggregate" => match def["spec"]["window"]["type"].as_str()? {
            "near" => crate::protocol::duration_seconds(&def["spec"]["window"]),
            "current" => unit_seconds(def["spec"]["window"]["unit"].as_str()?),
            _ => None,
        },
        "trend" => match def["spec"]["algorithm"].as_str()? {
            "mom" | "yoy" => crate::protocol::duration_seconds(&def["spec"]["period"]),
            "half" | "slope" | "streak" => {
                crate::protocol::duration_seconds(&def["spec"]["interval"])
            }
            _ => None,
        },
        _ => None,
    }
}

/// Compute the editor's suggested maxLag, or null when no positive whole-unit value exists.
pub fn default_max_lag(def: &Value) -> Option<Value> {
    let limit = max_lag_limit(def).filter(|limit| *limit >= 10.0)?;
    let target = (limit / 10.0).floor();
    Some(
        ["week", "day", "hour", "minute", "second"]
            .into_iter()
            .find_map(|unit| {
                let seconds = unit_seconds(unit).expect("constant unit");
                (seconds <= target)
                    .then(|| json!({"count": (target / seconds).floor() as i64, "unit": unit}))
            })
            .expect("second always fits a positive whole-second target"),
    )
}

/// Collect dependency cycles in the saved variable graph. Each cycle is reported once.
pub fn detect_dependency_cycles(host: &Value, variables: &Value) -> Vec<Value> {
    let Some(definitions) = variables.as_array() else {
        return Vec::new();
    };
    let mut nodes = BTreeMap::<String, Vec<String>>::new();
    for def in definitions {
        if let Some(code) = def["code"].as_str() {
            let mut deps: Vec<String> =
                variable_dependencies_inner(def, host, variables)["variables"]
                    .as_array()
                    .map(|values| {
                        values
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
            deps.retain(|dep| {
                dep != code
                    || definitions
                        .iter()
                        .any(|other| other["code"].as_str() == Some(dep))
            });
            nodes.entry(code.to_owned()).or_default().extend(deps);
        }
    }
    for deps in nodes.values_mut() {
        deps.sort();
        deps.dedup();
    }
    let mut state = BTreeMap::<String, u8>::new();
    let mut stack = Vec::<String>::new();
    let mut issues = Vec::new();
    let mut reported = BTreeSet::<String>::new();
    for node in nodes.keys() {
        visit_cycles(
            node,
            &nodes,
            &mut state,
            &mut stack,
            &mut reported,
            &mut issues,
        );
    }
    sort_issues(&mut issues);
    issues
}

#[cfg(test)]
mod max_lag_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn max_lag_limits_and_suggestions_follow_window_units() {
        assert_eq!(
            max_lag_limit(
                &json!({"kind":"aggregate","spec":{"window":{"type":"near","count":1,"unit":"day"}}})
            ),
            Some(86400.0)
        );
        assert_eq!(
            max_lag_limit(
                &json!({"kind":"aggregate","spec":{"window":{"type":"current","count":1,"unit":"hour"}}})
            ),
            Some(3600.0)
        );
        assert_eq!(
            max_lag_limit(
                &json!({"kind":"aggregate","spec":{"window":{"type":"previous","unit":"day"}}})
            ),
            None
        );
        assert_eq!(
            max_lag_limit(
                &json!({"kind":"trend","spec":{"algorithm":"mom","period":{"count":1,"unit":"week"}}})
            ),
            Some(604800.0)
        );
        assert_eq!(
            default_max_lag(
                &json!({"kind":"aggregate","spec":{"window":{"type":"near","count":1,"unit":"day"}}})
            ),
            Some(json!({"count":2,"unit":"hour"}))
        );
        assert_eq!(
            default_max_lag(
                &json!({"kind":"aggregate","spec":{"window":{"type":"near","count":1,"unit":"second"}}})
            ),
            None
        );
    }
}

#[cfg(test)]
mod descriptor_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn descriptor_values_preserve_type_and_calendar_rules() {
        assert!(descriptor_value_valid(
            &json!("2024-02-29"),
            &json!({"type":"date"})
        ));
        assert!(!descriptor_value_valid(
            &json!("2023-02-29"),
            &json!({"type":"date"})
        ));
        assert!(descriptor_value_valid(
            &json!("2024-01-01T00:00:00Z"),
            &json!({"type":"datetime"})
        ));
        assert!(!descriptor_value_valid(
            &json!("2024-01-01"),
            &json!({"type":"datetime"})
        ));
        assert!(descriptor_value_valid(
            &json!(["a"]),
            &json!({"type":"array"})
        ));
        assert!(!descriptor_value_valid(
            &json!([1]),
            &json!({"type":"array"})
        ));
    }
}

fn visit_cycles(
    node: &str,
    graph: &BTreeMap<String, Vec<String>>,
    state: &mut BTreeMap<String, u8>,
    stack: &mut Vec<String>,
    reported: &mut BTreeSet<String>,
    issues: &mut Issues,
) {
    if state.get(node) == Some(&2) {
        return;
    }
    state.insert(node.to_owned(), 1);
    stack.push(node.to_owned());
    if let Some(dependencies) = graph.get(node) {
        for dependency in dependencies {
            if !graph.contains_key(dependency) {
                continue;
            }
            if state.get(dependency) == Some(&1) {
                if let Some(start) = stack.iter().position(|item| item == dependency) {
                    let mut cycle = stack[start..].to_vec();
                    cycle.push(dependency.to_owned());
                    // Canonical rotation makes DFS back-edge reporting independent of traversal entry.
                    let ring = &cycle[..cycle.len() - 1];
                    let (offset, _) = ring
                        .iter()
                        .enumerate()
                        .min_by(|a, b| a.1.cmp(b.1))
                        .expect("nonempty cycle");
                    let mut canonical: Vec<String> = ring[offset..].to_vec();
                    canonical.extend_from_slice(&ring[..offset]);
                    canonical.push(canonical[0].clone());
                    let text = canonical.join(">");
                    if reported.insert(text.clone()) {
                        issues.push(issue1(
                            "dependencyCycle",
                            vec!["variables".into(), canonical[0].clone().into()],
                            "cycle",
                            json!(text),
                        ));
                    }
                }
            } else if state.get(dependency) != Some(&2) {
                visit_cycles(dependency, graph, state, stack, reported, issues);
            }
        }
    }
    stack.pop();
    state.insert(node.to_owned(), 2);
}
#[cfg(test)]
mod tests;

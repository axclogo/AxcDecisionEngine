//! JSON Schema 2020-12 for the v1 variable wire protocol.
use serde_json::{Map, Value, json};

pub(super) fn variable_schema(host: &Value) -> Value {
    let duration = json!({
        "type": "object", "additionalProperties": false, "required": ["count", "unit"],
        "properties": {
            "count": {"type": "integer", "minimum": 1},
            "unit": {"enum": ["second", "minute", "hour", "day", "week", "month", "quarter", "year"]}
        }
    });
    let tests = json!({
        "type": "array", "minItems": 1, "maxItems": 20,
        "items": {"type": "object", "additionalProperties": false, "required": ["inputs", "expected"], "properties": {
            "inputs": {"type": "object"}, "expected": {}
        }}
    });
    let events = object_keys(host, "events");
    let fields = object_keys(host, "fields");
    let aggregations = object_keys(host, "aggregations");
    let providers = object_keys(host, "providers");

    let aggregate = aggregate_schema(host, &events, &fields, &aggregations, &duration);
    let trend = trend_schema(host, &events, &fields, &aggregations, &duration);
    let lookup = lookup_schema(host, &fields, &providers);
    let expression = expression_schema(&events, &tests);
    let script = script_schema(&fields, &tests);
    let common = json!({
        "type": "object", "additionalProperties": false,
        "required": ["version", "code", "name", "description", "kind", "spec"],
        "properties": {
            "version": {"const": 1},
            "code": {
                "type": "string", "pattern": "^[a-z][a-z0-9_]{1,63}$",
                "not": {"enum": [
                    "true", "false", "null", "in", "as", "break", "const", "continue", "else", "for",
                    "function", "if", "import", "let", "loop", "package", "namespace", "return", "var", "void", "while"
                ]}
            },
            "name": {"type": "string", "minLength": 1, "maxLength": 32},
            "description": {"type": "string", "maxLength": 64},
            "kind": {"enum": ["aggregate", "trend", "lookup", "expression", "script"]},
            "spec": {}
        }
    });
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "VariableDefinition",
        "$defs": {"common": common},
        "oneOf": [aggregate, trend, lookup, expression, script]
    })
}

fn object_keys(value: &Value, key: &str) -> Vec<String> {
    let mut keys = value[key]
        .as_object()
        .map(|map| map.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    keys.sort();
    keys
}

fn string_enum(values: &[String]) -> Value {
    if values.is_empty() {
        json!({"not": {}})
    } else {
        json!({"enum": values})
    }
}

fn spec_branch(kind: &str, spec: Value) -> Value {
    json!({
        "allOf": [
            {"$ref": "#/$defs/common"},
            {
                "type": "object", "required": ["kind", "spec"],
                "properties": {"kind": {"const": kind}, "spec": spec}
            }
        ]
    })
}

fn scope_properties(
    host: &Value,
    events: &[String],
    fields: &[String],
    functions: &[String],
) -> Map<String, Value> {
    let top_n = &host["aggregations"]["top_n"]["topN"];
    let mut top_n_schema = json!({"type": "integer"});
    if let Some(min) = top_n.get("min") {
        top_n_schema["minimum"] = min.clone();
    }
    if let Some(max) = top_n.get("max") {
        top_n_schema["maximum"] = max.clone();
    }
    Map::from_iter([
        (
            "events".into(),
            json!({"type": "array", "minItems": 1, "maxItems": 10, "uniqueItems": true, "items": string_enum(events)}),
        ),
        (
            "precondition".into(),
            json!({"oneOf": [{"type": "null"}, {"type": "object"}]}),
        ),
        (
            "groupBy".into(),
            json!({"type": "array", "minItems": 1, "maxItems": 5, "uniqueItems": true, "items": string_enum(fields)}),
        ),
        ("function".into(), string_enum(functions)),
        ("target".into(), string_enum(fields)),
        ("topN".into(), top_n_schema),
    ])
}

fn function_scope_schema(
    host: &Value,
    events: &[String],
    fields: &[String],
    functions: &[String],
    function: &str,
    trend: bool,
) -> Value {
    let mut properties = scope_properties(host, events, fields, functions);
    properties.insert("function".into(), json!({"const": function}));
    let capability = &host["aggregations"][function];
    let takes_target = capability["targetTypes"].is_array();
    if let Some(types) = capability["targetTypes"].as_array() {
        let targets = fields
            .iter()
            .filter(|field| types.contains(&host["fields"][field.as_str()]["dataType"]))
            .cloned()
            .collect::<Vec<_>>();
        properties.insert("target".into(), string_enum(&targets));
    }
    let mut required = json!(["events", "precondition", "groupBy", "function"]);
    let mut rules = Vec::new();
    if takes_target {
        required
            .as_array_mut()
            .expect("required array")
            .push(json!("target"));
    } else {
        rules.push(json!({"not": {"anyOf": [{"required": ["target"]}, {"required": ["topN"]}]}}));
    }
    if function == "top_n" && !trend {
        required
            .as_array_mut()
            .expect("required array")
            .push(json!("topN"));
    } else if takes_target {
        rules.push(json!({"not": {"required": ["topN"]}}));
    }
    let mut schema = json!({
        "type": "object", "additionalProperties": false,
        "required": required, "properties": properties
    });
    if !rules.is_empty() {
        schema["allOf"] = Value::Array(rules);
    }
    schema
}

fn window_schema(host: &Value, function: &str) -> Value {
    let mut variants = Vec::new();
    for (unit, max) in [
        ("second", 3600),
        ("minute", 1440),
        ("hour", 720),
        ("day", 366),
        ("week", 104),
        ("month", 24),
        ("quarter", 8),
        ("year", 5),
    ] {
        variants.push(json!({"type": "object", "additionalProperties": false, "required": ["type", "count", "unit"], "properties": {
            "type": {"const": "near"}, "count": {"type": "integer", "minimum": 1, "maximum": max}, "unit": {"const": unit}
        }}));
    }
    variants.push(json!({"type": "object", "additionalProperties": false, "required": ["type", "count", "unit"], "properties": {
        "type": {"enum": ["current", "previous"]}, "count": {"const": 1},
        "unit": {"enum": ["hour", "day", "week", "month", "quarter", "year"]}
    }}));
    if host["aggregations"][function]["unbounded"] == true {
        variants.push(json!({"type": "object", "additionalProperties": false, "required": ["type"], "properties": {"type": {"const": "unbounded"}}}));
    }
    json!({"oneOf": variants})
}

fn aggregate_schema(
    host: &Value,
    events: &[String],
    fields: &[String],
    functions: &[String],
    duration: &Value,
) -> Value {
    let variants = functions
        .iter()
        .map(|function| {
            let scope = function_scope_schema(host, events, fields, functions, function, false);
            let mut properties = scope["properties"].as_object().cloned().expect("scope properties");
            properties.insert("window".into(), window_schema(host, function));
            properties.insert("maxLag".into(), json!({"oneOf": [{"type": "null"}, duration.clone()]}));
            let mut required = scope["required"].as_array().cloned().expect("scope required");
            required.push(json!("window"));
            required.push(json!("maxLag"));
            let mut rules = Vec::new();
            if let Some(scope_rules) = scope.get("allOf").and_then(Value::as_array) {
                rules.extend(scope_rules.clone());
            }
            rules.push(json!({"if": {"properties": {"window": {"properties": {"type": {"const": "previous"}}}}}, "then": {"properties": {"maxLag": {"type": "null"}}}}));
            json!({
                "type": "object", "additionalProperties": false,
                "required": required, "properties": properties, "allOf": rules
            })
        })
        .collect::<Vec<_>>();
    let spec = if variants.is_empty() {
        json!({"not": {}})
    } else {
        json!({"oneOf": variants})
    };
    spec_branch("aggregate", spec)
}

fn trend_schema(
    host: &Value,
    events: &[String],
    fields: &[String],
    aggregations: &[String],
    duration: &Value,
) -> Value {
    let functions = aggregations
        .iter()
        .filter(|function| matches!(function.as_str(), "count" | "sum" | "distinct"))
        .cloned()
        .collect::<Vec<_>>();
    let scope = if functions.is_empty() {
        json!({"not": {}})
    } else {
        let variants = functions
            .iter()
            .map(|function| function_scope_schema(host, events, fields, &functions, function, true))
            .collect::<Vec<_>>();
        json!({"oneOf": variants})
    };
    let mut properties = Map::new();
    properties.insert("scope".into(), scope);
    for key in ["period", "offset", "range", "interval"] {
        properties.insert(key.into(), duration.clone());
    }
    properties.insert(
        "algorithm".into(),
        json!({"enum": ["mom", "yoy", "half", "slope", "streak"]}),
    );
    properties.insert("thresholds".into(), json!({
        "type": "object", "additionalProperties": false, "required": ["up", "down"],
        "properties": {"up": {"type": "number", "minimum": 0}, "down": {"type": "number", "minimum": 0}}
    }));
    properties.insert("minTotal".into(), json!({"type": "integer", "minimum": 0}));
    properties.insert(
        "maxLag".into(),
        json!({"oneOf": [{"type": "null"}, duration.clone()]}),
    );
    let spec = json!({
        "type": "object", "additionalProperties": false,
        "required": ["scope", "algorithm", "thresholds", "minTotal", "maxLag"],
        "properties": properties,
        "allOf": [
            {"if": {"properties": {"algorithm": {"enum": ["mom", "yoy"]}}}, "then": {"required": ["period"], "not": {"anyOf": [{"required": ["offset"]}, {"required": ["range"]}, {"required": ["interval"]}]}}},
            {"if": {"properties": {"algorithm": {"const": "yoy"}}}, "then": {"required": ["offset"]}},
            {"if": {"properties": {"algorithm": {"enum": ["half", "slope", "streak"]}}}, "then": {"required": ["range", "interval"], "not": {"anyOf": [{"required": ["period"]}, {"required": ["offset"]}]}}}
        ]
    });
    spec_branch("trend", spec)
}

fn descriptor_schema(descriptor: &Value) -> Value {
    let mut schema = match descriptor["type"].as_str() {
        Some("string" | "enum") => json!({"type": "string"}),
        Some("number") => json!({"type": "number"}),
        Some("boolean") => json!({"type": "boolean"}),
        Some("array") => json!({"type": "array", "items": {"type": "string"}}),
        Some("date") => {
            json!({"type": "string", "format": "date", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"})
        }
        Some("datetime") => json!({"type": "string", "format": "date-time"}),
        _ => json!({"not": {}}),
    };
    if descriptor["type"] == "enum"
        && let Some(options) = descriptor["options"].as_array()
    {
        schema["enum"] = Value::Array(options.to_vec());
    }
    schema
}

fn failure_schema(default: Value) -> Value {
    json!({"oneOf": [
        {"type": "object", "additionalProperties": false, "required": ["mode"], "properties": {"mode": {"const": "fail"}}},
        {"type": "object", "additionalProperties": false, "required": ["mode", "value"], "properties": {"mode": {"const": "default"}, "value": default}}
    ]})
}

fn lookup_schema(host: &Value, fields: &[String], providers: &[String]) -> Value {
    let variants = providers
        .iter()
        .map(|provider| {
            let definition = &host["providers"][provider];
            let mut config_properties = Map::new();
            let mut config_required = Vec::new();
            for item in definition["config"].as_array().into_iter().flatten() {
                let Some(key) = item["key"].as_str() else { continue };
                config_required.push(json!(key));
                config_properties.insert(
                    key.into(),
                    json!({"type": "string", "enum": item["options"]}),
                );
            }
            let config = json!({
                "type": "object", "additionalProperties": false,
                "required": config_required, "properties": config_properties
            });
            let output = &definition["outputType"];
            let default = if let Some(key) = output["byConfigKey"].as_str() {
                let cases = output["map"].as_object().map(|map| {
                    map.iter().map(|(option, descriptor)| json!({
                        "if": {"properties": {(key): {"const": option}}, "required": [key]},
                        "then": {"properties": {"onMissing": {"properties": {"value": descriptor_schema(descriptor)}}}}
                    })).collect::<Vec<_>>()
                }).unwrap_or_default();
                let mut all = cases;
                all.push(json!({"if": {"properties": {(key): {"not": string_enum(&output["map"].as_object().map(|map| map.keys().cloned().collect::<Vec<_>>()).unwrap_or_default())}}, "required": [key]},
                    "then": {"properties": {"onMissing": {"properties": {"value": descriptor_schema(&output["default"])}}}}}));
                Value::Array(all)
            } else {
                json!({"properties": {"onMissing": {"properties": {"value": descriptor_schema(output)}}}})
            };
            let rules = vec![default];
            json!({
                "type": "object", "additionalProperties": false,
                "required": ["provider", "config", "key", "onMissing"],
                "properties": {
                    "provider": {"const": provider}, "config": config,
                    "key": string_enum(fields), "onMissing": failure_schema(json!({}))
                },
                "allOf": rules
            })
        })
        .collect::<Vec<_>>();
    let spec = if variants.is_empty() {
        json!({"not": {}})
    } else {
        json!({"oneOf": variants})
    };
    spec_branch("lookup", spec)
}

fn typed_failure_rules() -> Value {
    let mut rules = Vec::new();
    for (kind, value) in [
        ("string", json!({"type": "string"})),
        ("number", json!({"type": "number"})),
        ("boolean", json!({"type": "boolean"})),
        (
            "array",
            json!({"type": "array", "items": {"type": "string"}}),
        ),
        (
            "date",
            json!({"type": "string", "format": "date", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$"}),
        ),
        ("datetime", json!({"type": "string", "format": "date-time"})),
    ] {
        rules.push(
            json!({"if": {"properties": {"outputType": {"const": kind}}}, "then": {
                "properties": {"onError": {"properties": {"value": value}}}
            }}),
        );
    }
    Value::Array(rules)
}

fn expression_schema(events: &[String], tests: &Value) -> Value {
    let spec = json!({
        "type": "object", "additionalProperties": false,
        "required": ["event", "expression", "outputType", "onError", "tests"],
        "properties": {
            "event": {"oneOf": [{"type": "null"}, string_enum(events)]},
            "expression": {"type": "string", "minLength": 1, "maxLength": 2000},
            "outputType": {"enum": ["string", "number", "boolean", "date", "datetime", "array"]},
            "onError": failure_schema(json!({})), "tests": tests.clone()
        },
        "allOf": typed_failure_rules()
    });
    spec_branch("expression", spec)
}

fn script_schema(fields: &[String], tests: &Value) -> Value {
    let spec = json!({
        "type": "object", "additionalProperties": false,
        "required": ["inputs", "code", "outputType", "onError", "timeoutMs", "tests"],
        "properties": {
            "inputs": {"type": "array", "minItems": 1, "maxItems": 20, "items": {
                "type": "object", "additionalProperties": false, "required": ["name", "ref"], "properties": {
                    "name": {"type": "string", "pattern": "^[a-zA-Z_][a-zA-Z0-9_]{0,31}$"},
                    "ref": {"anyOf": [string_enum(fields), {"type": "string", "pattern": "^[a-z][a-z0-9_]{1,63}(?:\\.(?:value|category))?$"}]}
                }
            }},
            "code": {"type": "string", "maxLength": 20000},
            "outputType": {"enum": ["string", "number", "boolean", "date", "datetime", "array"]},
            "onError": failure_schema(json!({})), "timeoutMs": {"type": "integer", "minimum": 1, "maximum": 1000},
            "tests": tests.clone()
        },
        "allOf": typed_failure_rules()
    });
    spec_branch("script", spec)
}

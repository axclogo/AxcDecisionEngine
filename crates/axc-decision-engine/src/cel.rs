//! CEL integration, output validation, and variable test execution.
//!
//! `cel-interpreter` supplies the CEL evaluator; `cel-parser` is used directly
//! for reference analysis because `Program::references()` only returns the root
//! of a select chain, which is insufficient for dotted engine leaf names.
use crate::ScriptOutcome;
use crate::protocol::{EngineError, canonical_json, issue, parse_rfc3339, sort_issues};
use cel_interpreter::extractors::This;
use cel_interpreter::{
    Context as CelContext, ExecutionError, Program, Value as CelValue, functions,
};
use cel_parser::Parser;
use cel_parser::ast::{Expr, IdedExpr};
use chrono::NaiveDate;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

const MACROS: [&str; 7] = [
    "has",
    "all",
    "exists",
    "existsOne",
    "exists_one",
    "map",
    "filter",
];

fn names(host: &Value, key: &str) -> BTreeSet<String> {
    host["expression"][key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn parse(expression: &str) -> Result<IdedExpr, EngineError> {
    let trimmed = expression.trim_end();
    let incomplete = !trimmed.contains("//")
        && !trimmed.contains("/*")
        && (trimmed.ends_with([
            '+', '-', '*', '/', '%', '!', '&', '|', '?', ':', ',', '.', '(', '[', '{',
        ]) || trimmed
            .rsplit(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
            .next()
            .is_some_and(|word| matches!(word, "and" | "or" | "in")));
    if incomplete {
        return Err(EngineError::input(
            "definitionsInvalid",
            "CEL parse error: incomplete expression",
        ));
    }
    std::panic::catch_unwind(|| Parser::new().parse(expression))
        .map_err(|_| EngineError::input("definitionsInvalid", "CEL parse error: parser panic"))?
        .map_err(|e| EngineError::input("definitionsInvalid", format!("CEL parse error: {e}")))
}

fn issue_from_error(error: &EngineError) -> Value {
    let detail = error.detail.clone();
    if let Ok(issues) = serde_json::from_str::<Vec<Value>>(&detail) {
        if let Some(first) = issues.first() {
            return first.clone();
        }
    }
    issue("expressionSyntax", vec![], json!({"detail": detail}))
}

/// Return all compile-time expression issues, with empty paths relative to the
/// variable definition. Callers add the definition prefix when needed.
pub fn expression_issues(expression: &str, host: &Value, known: &[String]) -> Vec<Value> {
    match expression_references(expression, host, known) {
        Ok(_) => Vec::new(),
        Err(error) => vec![issue_from_error(&error)],
    }
}

fn source_identifiers(expression: &str) -> Vec<String> {
    let bytes = expression.as_bytes();
    let mut result = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let mut next = i;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if next < bytes.len() && bytes[next] == b'(' {
                    result.push(expression[start..i].to_owned());
                }
            }
            _ => i += 1,
        }
    }
    result
}

fn validate_calls(expression: &str, host: &Value) -> Result<(), EngineError> {
    let global = names(host, "functions");
    let methods = names(host, "methods");
    for name in source_identifiers(expression) {
        if MACROS.contains(&name.as_str()) {
            let allowed = if name == "has" {
                global.contains(&name)
            } else {
                methods.contains(&name)
            };
            if !allowed {
                return Err(call_error(&name));
            }
        }
    }
    let ast = parse(expression)?;
    validate_ast_calls(&ast, &global, &methods)
}

fn call_error(name: &str) -> EngineError {
    let mut issues = vec![issue(
        "expressionSyntax",
        vec![],
        json!({"detail": format!("function '{name}' is not allowed")}),
    )];
    sort_issues(&mut issues);
    EngineError::input("definitionsInvalid", canonical_json(&issues))
}

fn is_builtin_operator(name: &str) -> bool {
    matches!(
        name,
        "_?_:_"
            | "_&&_"
            | "_||_"
            | "!_"
            | "_-_"
            | "_+_"
            | "_*_"
            | "_/_"
            | "_%_"
            | "_==_"
            | "_!=_"
            | "_>=_"
            | "_<=_"
            | "_>_"
            | "_<_"
            | "-_"
            | "_[_]"
            | "_[?_]"
            | "_?._"
            | "@in"
            | "@not_strictly_false"
    )
}

fn validate_ast_calls(
    ast: &IdedExpr,
    global: &BTreeSet<String>,
    methods: &BTreeSet<String>,
) -> Result<(), EngineError> {
    match &ast.expr {
        Expr::Call(call) => {
            // Only parser-generated operators bypass the host function whitelist.
            if !is_builtin_operator(&call.func_name) {
                let allowed = if call.target.is_some() {
                    methods.contains(&call.func_name)
                } else {
                    global.contains(&call.func_name)
                };
                if !allowed {
                    return Err(call_error(&call.func_name));
                }
            }
            if let Some(target) = &call.target {
                validate_ast_calls(target, global, methods)?;
            }
            for arg in &call.args {
                validate_ast_calls(arg, global, methods)?;
            }
        }
        Expr::Select(select) => validate_ast_calls(&select.operand, global, methods)?,
        Expr::List(list) => {
            for item in &list.elements {
                validate_ast_calls(item, global, methods)?;
            }
        }
        Expr::Map(map) => {
            for entry in &map.entries {
                match &entry.expr {
                    cel_parser::ast::EntryExpr::MapEntry(e) => {
                        validate_ast_calls(&e.key, global, methods)?;
                        validate_ast_calls(&e.value, global, methods)?;
                    }
                    cel_parser::ast::EntryExpr::StructField(e) => {
                        validate_ast_calls(&e.value, global, methods)?
                    }
                }
            }
        }
        Expr::Struct(s) => {
            for entry in &s.entries {
                match &entry.expr {
                    cel_parser::ast::EntryExpr::MapEntry(e) => {
                        validate_ast_calls(&e.key, global, methods)?;
                        validate_ast_calls(&e.value, global, methods)?;
                    }
                    cel_parser::ast::EntryExpr::StructField(e) => {
                        validate_ast_calls(&e.value, global, methods)?
                    }
                }
            }
        }
        Expr::Comprehension(c) => {
            validate_ast_calls(&c.iter_range, global, methods)?;
            validate_ast_calls(&c.accu_init, global, methods)?;
            validate_ast_calls(&c.loop_cond, global, methods)?;
            validate_ast_calls(&c.loop_step, global, methods)?;
            validate_ast_calls(&c.result, global, methods)?;
        }
        _ => {}
    }
    Ok(())
}

fn reference_error(name: &str) -> EngineError {
    let issues = vec![issue("unknownReference", vec![], json!({"name": name}))];
    EngineError::input("definitionsInvalid", canonical_json(&issues))
}

fn select_chain(ast: &IdedExpr) -> Option<(String, Vec<String>)> {
    match &ast.expr {
        Expr::Ident(name) if !name.starts_with('@') => Some((name.clone(), Vec::new())),
        Expr::Select(select) => {
            let (root, mut fields) = select_chain(&select.operand)?;
            fields.push(select.field.clone());
            Some((root, fields))
        }
        _ => None,
    }
}

fn collect_references(
    ast: &IdedExpr,
    known: &BTreeSet<String>,
    bound: &mut BTreeSet<String>,
    refs: &mut BTreeSet<String>,
) -> Result<(), EngineError> {
    match &ast.expr {
        Expr::Ident(name) if !name.starts_with('@') => {
            if !bound.contains(name) {
                if !known.contains(name) {
                    return Err(reference_error(name));
                }
                refs.insert(name.clone());
            }
        }
        Expr::Select(_) => {
            if let Some((root, fields)) = select_chain(ast) {
                if bound.contains(&root) {
                    return Ok(());
                }
                let mut candidate = root.clone();
                let mut found = None;
                if known.contains(&candidate) {
                    found = Some(candidate.clone());
                }
                for field in &fields {
                    candidate.push('.');
                    candidate.push_str(field);
                    if known.contains(&candidate) {
                        found = Some(candidate.clone());
                    }
                }
                let name = found.ok_or_else(|| reference_error(&candidate))?;
                if !bound.contains(&name) {
                    refs.insert(name);
                }
            }
        }
        Expr::Call(call) => {
            if let Some(target) = &call.target {
                collect_references(target, known, bound, refs)?;
            }
            for arg in &call.args {
                collect_references(arg, known, bound, refs)?;
            }
        }
        Expr::List(list) => {
            for item in &list.elements {
                collect_references(item, known, bound, refs)?;
            }
        }
        Expr::Map(map) => {
            for entry in &map.entries {
                match &entry.expr {
                    cel_parser::ast::EntryExpr::MapEntry(e) => {
                        collect_references(&e.key, known, bound, refs)?;
                        collect_references(&e.value, known, bound, refs)?;
                    }
                    cel_parser::ast::EntryExpr::StructField(e) => {
                        collect_references(&e.value, known, bound, refs)?
                    }
                }
            }
        }
        Expr::Struct(s) => {
            for entry in &s.entries {
                match &entry.expr {
                    cel_parser::ast::EntryExpr::MapEntry(e) => {
                        collect_references(&e.key, known, bound, refs)?;
                        collect_references(&e.value, known, bound, refs)?;
                    }
                    cel_parser::ast::EntryExpr::StructField(e) => {
                        collect_references(&e.value, known, bound, refs)?
                    }
                }
            }
        }
        Expr::Comprehension(c) => {
            collect_references(&c.iter_range, known, bound, refs)?;
            collect_references(&c.accu_init, known, bound, refs)?;
            let mut inner = bound.clone();
            inner.insert(c.iter_var.clone());
            if let Some(var2) = &c.iter_var2 {
                inner.insert(var2.clone());
            }
            inner.insert(c.accu_var.clone());
            collect_references(&c.loop_cond, known, &mut inner, refs)?;
            collect_references(&c.loop_step, known, &mut inner, refs)?;
            collect_references(&c.result, known, &mut inner, refs)?;
        }
        _ => {}
    }
    Ok(())
}

/// Parse an expression, validate its function/macro whitelist, and return the
/// longest matching known name for each dotted reference (sorted, deduplicated).
pub fn expression_references(
    expression: &str,
    host: &Value,
    known: &[String],
) -> Result<Vec<String>, EngineError> {
    let ast = parse(expression)?;
    validate_calls(expression, host)?;
    let mut refs = BTreeSet::new();
    collect_references(
        &ast,
        &known.iter().cloned().collect(),
        &mut BTreeSet::new(),
        &mut refs,
    )?;
    Ok(refs.into_iter().collect())
}

fn json_to_cel(value: &Value) -> Result<CelValue, String> {
    Ok(match value {
        Value::Null => CelValue::Null,
        Value::Bool(b) => CelValue::Bool(*b),
        // Engine `number` always maps to CEL double, including JSON integers.
        Value::Number(n) => {
            CelValue::Float(n.as_f64().ok_or("number is outside CEL double range")?)
        }
        Value::String(s) => CelValue::String(s.clone().into()),
        Value::Array(a) => CelValue::List(
            a.iter()
                .map(json_to_cel)
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        ),
        Value::Object(o) => CelValue::Map(
            o.iter()
                .map(|(k, v)| Ok((k.clone().into(), json_to_cel(v)?)))
                .collect::<Result<HashMap<cel_interpreter::objects::Key, CelValue>, String>>()?
                .into(),
        ),
    })
}
use std::collections::HashMap;

fn insert_nested(root: &mut Map<String, Value>, parts: &[&str], value: Value) {
    let Some((head, tail)) = parts.split_first() else {
        return;
    };
    if tail.is_empty() {
        root.insert((*head).to_owned(), value);
        return;
    }
    let entry = root
        .entry((*head).to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    insert_nested(entry.as_object_mut().unwrap(), tail, value);
}

fn input_context(input: &Value) -> Result<CelContext<'static>, String> {
    let object = input
        .as_object()
        .ok_or("CEL input must be a flat JSON object")?;
    let mut nested = Map::new();
    for (name, value) in object {
        insert_nested(
            &mut nested,
            &name.split('.').collect::<Vec<_>>(),
            value.clone(),
        );
    }
    let mut ctx = CelContext::empty();
    for (name, value) in nested {
        ctx.add_variable_from_value(name, json_to_cel(&value)?);
    }
    Ok(ctx)
}

fn cel_to_json(value: &CelValue) -> Result<Value, String> {
    Ok(match value {
        CelValue::Null => Value::Null,
        CelValue::Bool(b) => Value::Bool(*b),
        CelValue::Int(i) => json!(i),
        CelValue::UInt(u) => json!(u),
        CelValue::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .ok_or("non-finite CEL double cannot be represented in JSON")?,
        CelValue::String(s) => Value::String(s.to_string()),
        CelValue::List(list) => Value::Array(
            list.iter()
                .map(cel_to_json)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        CelValue::Map(map) => {
            let mut object = Map::new();
            for (key, value) in map.map.iter() {
                let key = match key {
                    cel_interpreter::objects::Key::String(s) => s.to_string(),
                    other => return Err(format!("non-string CEL map key {other:?}")),
                };
                object.insert(key, cel_to_json(value)?);
            }
            Value::Object(object)
        }
        CelValue::Bytes(_) => {
            return Err("CEL bytes are not supported by engine output types".into());
        }
        _ => return Err(format!("CEL value {value:?} cannot be represented in JSON")),
    })
}

fn rust_matches(
    This(this): This<Arc<String>>,
    pattern: Arc<String>,
) -> Result<bool, ExecutionError> {
    Regex::new(&pattern)
        .map(|re| re.is_match(&this))
        .map_err(|e| ExecutionError::function_error("matches", format!("invalid regex: {e}")))
}

fn configured_context(host: &Value, input: &Value) -> Result<CelContext<'static>, String> {
    let mut ctx = input_context(input)?;
    let global = names(host, "functions");
    let methods = names(host, "methods");
    for name in &global {
        match name.as_str() {
            "contains" => ctx.add_function("contains", functions::contains),
            "size" => ctx.add_function("size", functions::size),
            "startsWith" => ctx.add_function("startsWith", functions::starts_with),
            "endsWith" => ctx.add_function("endsWith", functions::ends_with),
            "matches" => ctx.add_function("matches", rust_matches),
            "string" => ctx.add_function("string", functions::string),
            "int" => ctx.add_function("int", functions::int),
            "double" => ctx.add_function("double", functions::double),
            "uint" => ctx.add_function("uint", functions::uint),
            _ => {}
        }
    }
    for name in &methods {
        match name.as_str() {
            "contains" => ctx.add_function("contains", functions::contains),
            "size" => ctx.add_function("size", functions::size),
            "startsWith" => ctx.add_function("startsWith", functions::starts_with),
            "endsWith" => ctx.add_function("endsWith", functions::ends_with),
            "matches" => ctx.add_function("matches", rust_matches),
            "string" => ctx.add_function("string", functions::string),
            _ => {}
        }
    }
    Ok(ctx)
}

fn output_error(output_type: &str) -> String {
    format!("result does not match outputType '{output_type}'")
}

pub fn output_value_matches(value: &Value, output_type: &str) -> bool {
    match output_type {
        "string" | "date" | "datetime" => value.is_string(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "array" => value
            .as_array()
            .is_some_and(|a| a.iter().all(Value::is_string)),
        _ => false,
    }
}

/// Validate the engine output contract, including strict date/datetime syntax.
pub fn validate_output_type(value: Value, output_type: &str) -> Result<Value, String> {
    if !OUTPUT_TYPES_PUBLIC.contains(&output_type) {
        return Err(format!("unknown outputType '{output_type}'"));
    }
    if !output_value_matches(&value, output_type) {
        return Err(output_error(output_type));
    }
    let value = if output_type == "number" {
        let number = value
            .as_f64()
            .and_then(serde_json::Number::from_f64)
            .ok_or_else(|| output_error(output_type))?;
        Value::Number(number)
    } else {
        value
    };
    match (output_type, &value) {
        ("date", Value::String(s)) => {
            let parsed =
                NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| output_error(output_type))?;
            if parsed.format("%Y-%m-%d").to_string() != *s {
                return Err(output_error(output_type));
            }
        }
        ("datetime", Value::String(s)) => {
            parse_rfc3339(s).ok_or_else(|| output_error(output_type))?;
        }
        _ => {}
    }
    Ok(value)
}
const OUTPUT_TYPES_PUBLIC: [&str; 6] = ["string", "number", "boolean", "date", "datetime", "array"];

/// Compile and evaluate CEL against a flat name -> JSON value input object.
/// Type errors are runtime errors; the pinned interpreter already enforces the
/// required int/double arithmetic without an eager static branch check.
pub fn evaluate_expression(
    expression: &str,
    input: &Value,
    host: &Value,
    output_type: &str,
) -> Result<Value, String> {
    let value = evaluate_expression_value(expression, input, host)?;
    let value = if output_type == "number" {
        match value {
            Value::Number(n) => {
                serde_json::Number::from_f64(n.as_f64().ok_or("non-finite CEL double")?)
                    .map(Value::Number)
                    .ok_or("non-finite CEL double")?
            }
            _ => return Err(output_error(output_type)),
        }
    } else {
        value
    };
    validate_output_type(value, output_type)
}

/// Evaluate CEL without applying the declared output-type contract.
/// The decision executor uses this to distinguish runtime errors from type mismatches.
pub fn evaluate_expression_value(
    expression: &str,
    input: &Value,
    host: &Value,
) -> Result<Value, String> {
    let known = input
        .as_object()
        .map(|o| o.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    expression_references(expression, host, &known).map_err(|e| e.detail)?;
    let program = std::panic::catch_unwind(|| Program::compile(expression))
        .map_err(|_| "CEL compile error: parser panic".to_string())?
        .map_err(|e| e.to_string())?;
    let ctx = configured_context(host, input)?;
    // Some upstream CEL value combinations reach `todo!()` instead of a typed
    // execution error. User expressions must never crash the host process.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| program.execute(&ctx)))
        .map_err(|_| "CEL runtime panic".to_string())?
        .map_err(|e: ExecutionError| e.to_string())?;
    cel_to_json(&result)
}

fn test_failure(index: usize, reason: &str, detail: impl Into<String>) -> Value {
    json!({"index": index, "pass": false, "reason": reason, "detail": detail.into()})
}

fn json_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(a), Some(b)) => a == b,
            _ => a == b,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| json_equal(a, b))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| json_equal(value, other)))
        }
        _ => left == right,
    }
}

fn known_names(def: &Value, host: &Value, variables: &Value) -> Vec<String> {
    if def["kind"] == "expression" {
        let mut known = Vec::new();
        if let Some(fields) =
            host["events"][def["spec"]["event"].as_str().unwrap_or("")]["fields"].as_array()
        {
            known.extend(fields.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        if let Some(defs) = variables.as_array() {
            for variable in defs {
                if variable["code"] == def["code"] {
                    continue;
                }
                let code = variable["code"].as_str().unwrap_or_default();
                if variable["kind"] == "trend" {
                    known.push(format!("{code}.value"));
                    known.push(format!("{code}.category"));
                } else {
                    known.push(code.to_owned());
                }
            }
        }
        // Test inputs are an explicit source of leaf names, including editor
        // drafts whose saved variable/event catalog has not caught up yet.
        if let Some(tests) = def["spec"]["tests"].as_array() {
            for test in tests {
                if let Some(inputs) = test["inputs"].as_object() {
                    known.extend(inputs.keys().cloned());
                }
            }
        }
        known.sort();
        known.dedup();
        return known;
    }
    let mut known = def["spec"]["inputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["name"].as_str())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    known.sort();
    known
}

/// Run expression or script tests without applying `onError` defaults.
/// Script test calls intentionally have no shared script budget.
pub fn run_variable_tests(
    def: &Value,
    host: &Value,
    variables: &Value,
    script_runtime: Option<&dyn crate::ScriptRuntime>,
) -> Result<Vec<Value>, EngineError> {
    let kind = def["kind"].as_str().unwrap_or_default();
    if !matches!(kind, "expression" | "script") {
        return Err(EngineError::input(
            "definitionsInvalid",
            "run_variable_tests requires an expression or script variable",
        ));
    }
    let host_issues = crate::host::validate_host(host);
    if !host_issues.is_empty() {
        return Err(EngineError::input(
            "hostInvalid",
            canonical_json(&host_issues),
        ));
    }
    if !variables.is_array() {
        return Err(EngineError::input(
            "definitionsInvalid",
            "variables must be an array",
        ));
    }
    let mut issues = crate::variable::validate_variable_inner(def, host, variables);
    if !issues.is_empty() {
        sort_issues(&mut issues);
        return Err(EngineError::input(
            "definitionsInvalid",
            canonical_json(&issues),
        ));
    }
    let known = known_names(def, host, variables);
    let expression = def["spec"]["expression"].as_str().unwrap_or_default();
    if kind == "expression" {
        // Surface validation syntax/reference problems as an EngineError whose
        // detail contains the canonical issue array (including empty paths).
        expression_references(expression, host, &known)?;
    }
    let output_type = def["spec"]["outputType"].as_str().unwrap_or_default();
    let tests = def["spec"]["tests"].as_array().cloned().unwrap_or_default();
    let mut results = Vec::with_capacity(tests.len());
    for (index, test) in tests.iter().enumerate() {
        let inputs = &test["inputs"];
        let missing = if kind == "expression" {
            expression_references(expression, host, &known)
                .ok()
                .unwrap_or_default()
                .into_iter()
                .filter(|name| inputs.get(name).is_none())
                .collect::<Vec<_>>()
        } else {
            def["spec"]["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|i| i["name"].as_str())
                .filter(|name| inputs.get(*name).is_none())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        if !missing.is_empty() {
            results.push(test_failure(index, "missingInput", missing.join(", ")));
            continue;
        }
        if kind == "expression" {
            match evaluate_expression(expression, inputs, host, output_type) {
                Ok(value) => {
                    let pass = json_equal(&value, &test["expected"]);
                    let mut result = json!({"index": index, "pass": pass, "value": value});
                    if !pass {
                        result["reason"] = json!("mismatch");
                    }
                    results.push(result);
                }
                Err(error) if error == output_error(output_type) => {
                    results.push(test_failure(index, "typeMismatch", error))
                }
                Err(error) => results.push(test_failure(index, "runtimeError", error)),
            }
            continue;
        }
        let Some(runtime) = script_runtime else {
            results.push(test_failure(
                index,
                "noScriptRuntime",
                "no script runtime supplied",
            ));
            continue;
        };
        let timeout = def["spec"]["timeoutMs"].as_u64().unwrap_or(0);
        let code = def["spec"]["code"].as_str().unwrap_or_default();
        match runtime.run(code, inputs, timeout) {
            Ok(ScriptOutcome::Ok { value, .. }) => match validate_output_type(value, output_type) {
                Ok(value) => {
                    let pass = json_equal(&value, &test["expected"]);
                    let mut result = json!({"index": index, "pass": pass, "value": value});
                    if !pass {
                        result["reason"] = json!("mismatch");
                    }
                    results.push(result);
                }
                Err(error) => results.push(test_failure(index, "typeMismatch", error)),
            },
            Ok(ScriptOutcome::Error { error, .. }) => {
                results.push(test_failure(index, "runtimeError", error))
            }
            Ok(ScriptOutcome::Timeout { .. }) => {
                results.push(test_failure(index, "timeout", "script runtime timed out"))
            }
            Err(error) => results.push(test_failure(index, "runtimeError", error)),
        }
    }
    Ok(results)
}

#[cfg(test)]
mod private_regression_tests {
    use super::*;

    #[test]
    fn scanner_ast_and_reference_edges_are_total() {
        assert_eq!(source_identifiers("// has(x)\n size(a)"), vec!["size"]);
        assert_eq!(source_identifiers("/* all(x,y) */ size(a)"), vec!["size"]);
        assert_eq!(source_identifiers("'unterminated"), Vec::<String>::new());
        let host = json!({"expression":{"functions":["size"],"methods":["size","all"]}});
        let global = names(&host, "functions");
        let methods = names(&host, "methods");
        for expression in ["Test{a: size('x')}", "{'a': size('x')}"] {
            let ast = parse(expression).unwrap();
            validate_ast_calls(&ast, &global, &methods).unwrap();
            let mut refs = BTreeSet::new();
            collect_references(&ast, &BTreeSet::new(), &mut BTreeSet::new(), &mut refs).unwrap();
        }
        let ast = parse("{'a':1}.all(k, v, k == 'a')").unwrap();
        validate_ast_calls(&ast, &global, &methods).unwrap();
        assert!(
            collect_references(
                &ast,
                &BTreeSet::new(),
                &mut BTreeSet::new(),
                &mut BTreeSet::new()
            )
            .is_err()
        );
        assert!(input_context(&Value::Null).is_err());
        let huge = serde_json::from_str::<Value>("1e400").unwrap();
        assert!(json_equal(&huge, &huge));
        let mut root = Map::new();
        insert_nested(&mut root, &[], json!(1));
        assert!(root.is_empty());
        let def = json!({"code":"v","kind":"expression","spec":{"event":null,"expression":"1","outputType":"number","tests":[{"inputs":{"x":1},"expected":1}]}});
        assert_eq!(
            known_names(&def, &host, &json!([{"code":"t","kind":"trend"}])),
            vec!["t.category", "t.value", "x"]
        );
    }

    #[test]
    fn manually_built_struct_map_and_comprehension_nodes_are_visited() {
        use cel_parser::ast::{
            ComprehensionExpr, EntryExpr, Expr, IdedEntryExpr, IdedExpr, ListExpr, MapEntryExpr,
            MapExpr, StructExpr, StructFieldExpr,
        };
        use cel_parser::reference::Val;
        fn node(expr: Expr) -> IdedExpr {
            IdedExpr { id: 0, expr }
        }
        fn int() -> IdedExpr {
            node(Expr::Literal(Val::Int(1)))
        }
        fn entry(expr: EntryExpr) -> IdedEntryExpr {
            IdedEntryExpr { id: 0, expr }
        }
        let map_entry = entry(EntryExpr::MapEntry(MapEntryExpr {
            key: int(),
            value: int(),
            optional: false,
        }));
        let struct_field = entry(EntryExpr::StructField(StructFieldExpr {
            field: "f".into(),
            value: int(),
            optional: false,
        }));
        let global = BTreeSet::new();
        let methods = BTreeSet::new();
        for ast in [
            node(Expr::Map(MapExpr {
                entries: vec![map_entry.clone(), struct_field.clone()],
            })),
            node(Expr::Struct(StructExpr {
                type_name: "T".into(),
                entries: vec![map_entry, struct_field],
            })),
        ] {
            validate_ast_calls(&ast, &global, &methods).unwrap();
            collect_references(
                &ast,
                &BTreeSet::new(),
                &mut BTreeSet::new(),
                &mut BTreeSet::new(),
            )
            .unwrap();
        }
        let comprehension = node(Expr::Comprehension(ComprehensionExpr {
            iter_range: Box::new(node(Expr::List(ListExpr {
                elements: vec![int()],
            }))),
            iter_var: "x".into(),
            iter_var2: Some("y".into()),
            accu_var: "acc".into(),
            accu_init: Box::new(int()),
            loop_cond: Box::new(node(Expr::Literal(Val::Boolean(true)))),
            loop_step: Box::new(int()),
            result: Box::new(node(Expr::Ident("acc".into()))),
        }));
        validate_ast_calls(&comprehension, &global, &methods).unwrap();
        collect_references(
            &comprehension,
            &BTreeSet::new(),
            &mut BTreeSet::new(),
            &mut BTreeSet::new(),
        )
        .unwrap();
    }

    #[test]
    fn cel_output_rejects_non_json_values() {
        use cel_interpreter::Value as CelValue;
        use cel_interpreter::objects::{Key, Map as CelMap};
        use std::sync::Arc;
        assert!(cel_to_json(&CelValue::Bytes(Arc::new(vec![1]))).is_err());
        assert!(cel_to_json(&CelValue::Function(Arc::new("f".into()), None)).is_err());
        assert!(
            cel_to_json(&CelValue::Map(CelMap {
                map: Arc::new(std::collections::HashMap::from([(
                    Key::Int(1),
                    CelValue::Int(1)
                )]))
            }))
            .is_err()
        );
    }
}

#[cfg(test)]
mod equality_tests {
    use super::*;

    #[test]
    fn json_equality_ignores_object_order_but_not_array_order() {
        assert!(json_equal(
            &json!({"a":1,"b":[true]}),
            &json!({"b":[true],"a":1.0})
        ));
        assert!(!json_equal(&json!([1, 2]), &json!([2, 1])));
        assert!(!json_equal(&json!({"a":1}), &json!({"a":1,"b":2})));
    }
}
#[cfg(test)]
mod tests;

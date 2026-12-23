use ::axc_decision_engine as core;
use serde_json::Value;
use wasm_bindgen::prelude::*;

fn value(input: &JsValue) -> Result<Value, JsValue> {
    if input.is_undefined() {
        return Ok(Value::Null);
    }
    let text = js_sys::JSON::stringify(input)
        .map_err(|_| {
            error(core::EngineError::input(
                "snapshotShape",
                "value is not JSON serializable",
            ))
        })?
        .as_string()
        .ok_or_else(|| {
            error(core::EngineError::input(
                "snapshotShape",
                "value is not JSON serializable",
            ))
        })?;
    serde_json::from_str(&text)
        .map_err(|e| error(core::EngineError::input("snapshotShape", e.to_string())))
}
fn output(input: &impl serde::Serialize) -> Result<JsValue, JsValue> {
    let text = serde_json::to_string(input)
        .map_err(|e| error(core::EngineError::input("snapshotShape", e.to_string())))?;
    js_sys::JSON::parse(&text).map_err(|_| {
        error(core::EngineError::input(
            "snapshotShape",
            "invalid JSON output",
        ))
    })
}
fn error(error: core::EngineError) -> JsValue {
    let payload = serde_json::to_string(&error.json()).expect("engine error is serializable");
    let value = js_sys::Error::new(&payload);
    let _ = js_sys::Reflect::set(&value, &"kind".into(), &error.kind.into());
    let _ = js_sys::Reflect::set(&value, &"code".into(), &error.code.into());
    let _ = js_sys::Reflect::set(&value, &"detail".into(), &error.detail.into());
    value.into()
}
struct JsRuntime(js_sys::Function);
impl core::ScriptRuntime for JsRuntime {
    fn run(
        &self,
        code: &str,
        input: &Value,
        timeout_ms: u64,
    ) -> Result<core::ScriptOutcome, String> {
        let result = self
            .0
            .call3(
                &JsValue::UNDEFINED,
                &JsValue::from_str(code),
                &output(input).map_err(|e| format!("{e:?}"))?,
                &JsValue::from_f64(timeout_ms as f64),
            )
            .map_err(|e| format!("{e:?}"))?;
        if result.is_undefined() || result.is_null() {
            return Err("script runtime returned no value".into());
        }
        let result = value(&result).map_err(|e| format!("{e:?}"))?;
        Ok(core::ScriptOutcome::from_reply(&result))
    }
}
#[wasm_bindgen(js_name = validateHost)]
pub fn validate_host(host: JsValue) -> Result<JsValue, JsValue> {
    output(&core::validate_host(&value(&host)?))
}
#[wasm_bindgen(js_name = validateVariable)]
pub fn validate_variable(
    def: JsValue,
    host: JsValue,
    variables: JsValue,
) -> Result<JsValue, JsValue> {
    output(
        &core::validate_variable(&value(&def)?, &value(&host)?, &value(&variables)?)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = validateDecisionSet)]
pub fn validate_decision_set(
    set: JsValue,
    host: JsValue,
    variables: JsValue,
) -> Result<JsValue, JsValue> {
    output(
        &core::validate_decision_set(&value(&set)?, &value(&host)?, &value(&variables)?)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = definitionHash)]
pub fn definition_hash(def: JsValue) -> Result<JsValue, JsValue> {
    output(&core::definition_hash(&value(&def)?))
}

#[wasm_bindgen(js_name = protocolVersion)]
pub fn protocol_version() -> u32 {
    core::PROTOCOL_VERSION
}
#[wasm_bindgen(js_name = protocolConstants)]
pub fn protocol_constants() -> Result<JsValue, JsValue> {
    output(&core::protocol_constants())
}

#[wasm_bindgen(js_name = variableDependencies)]
pub fn variable_dependencies(
    def: JsValue,
    host: JsValue,
    variables: JsValue,
) -> Result<JsValue, JsValue> {
    output(
        &core::variable_dependencies(&value(&def)?, &value(&host)?, &value(&variables)?)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = strategyDependencies)]
pub fn strategy_dependencies(
    strategy: JsValue,
    host: JsValue,
    variables: JsValue,
) -> Result<JsValue, JsValue> {
    output(
        &core::strategy_dependencies(&value(&strategy)?, &value(&host)?, &value(&variables)?)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = variableJsonSchema)]
pub fn variable_json_schema(host: JsValue) -> Result<JsValue, JsValue> {
    output(&core::variable_json_schema(&value(&host)?).map_err(error)?)
}
#[wasm_bindgen(js_name = buildCatalog)]
pub fn build_catalog(
    host: JsValue,
    variables: JsValue,
    event_code: String,
    earlier_strategies: JsValue,
) -> Result<JsValue, JsValue> {
    let earlier: Vec<String> = serde_json::from_value(value(&earlier_strategies)?)
        .map_err(|e| error(core::EngineError::input("snapshotShape", e.to_string())))?;
    output(
        &core::build_catalog(&value(&host)?, &value(&variables)?, &event_code, &earlier)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = defaultMaxLag)]
pub fn default_max_lag(def: JsValue) -> Result<JsValue, JsValue> {
    match core::default_max_lag(&value(&def)?) {
        Some(v) => output(&v),
        None => Ok(JsValue::NULL),
    }
}
#[wasm_bindgen(js_name = trendFromSeries)]
pub fn trend_from_series(
    algorithm: String,
    points: JsValue,
    thresholds: JsValue,
    min_total: f64,
) -> Result<JsValue, JsValue> {
    let points: Vec<f64> = serde_json::from_value(value(&points)?)
        .map_err(|e| error(core::EngineError::input("snapshotShape", e.to_string())))?;
    let min_total = js_integer(min_total)?;
    output(
        &core::trend_from_series(&algorithm, &points, &value(&thresholds)?, min_total)
            .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = trendFromPeriods)]
pub fn trend_from_periods(
    current: f64,
    previous: f64,
    thresholds: JsValue,
    min_total: f64,
) -> Result<JsValue, JsValue> {
    let min_total = js_integer(min_total)?;
    output(
        &core::trend_from_periods(current, previous, &value(&thresholds)?, min_total)
            .map_err(error)?,
    )
}
fn js_integer(value: f64) -> Result<i64, JsValue> {
    if value.fract() == 0.0 && value >= i64::MIN as f64 && value <= i64::MAX as f64 {
        Ok(value as i64)
    } else {
        Err(error(core::EngineError::input(
            "definitionsInvalid",
            "expected integer",
        )))
    }
}
#[wasm_bindgen(js_name = runVariableTests)]
pub fn run_variable_tests(
    def: JsValue,
    host: JsValue,
    variables: JsValue,
    script_runtime: Option<js_sys::Function>,
) -> Result<JsValue, JsValue> {
    let runtime = script_runtime.map(JsRuntime);
    output(
        &core::run_variable_tests(
            &value(&def)?,
            &value(&host)?,
            &value(&variables)?,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
        .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = compile)]
pub fn compile(set: JsValue, host: JsValue, variables: JsValue) -> Result<JsValue, JsValue> {
    output(&core::compile(&value(&set)?, &value(&host)?, &value(&variables)?).map_err(error)?)
}
#[wasm_bindgen(js_name = plan)]
pub fn plan(
    compiled: JsValue,
    event_code: String,
    event_id: String,
    event_record: JsValue,
) -> Result<JsValue, JsValue> {
    output(
        &core::plan(
            &value(&compiled)?,
            &event_code,
            &event_id,
            &value(&event_record)?,
        )
        .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = decide)]
pub fn decide(
    compiled: JsValue,
    input: JsValue,
    script_runtime: Option<js_sys::Function>,
) -> Result<JsValue, JsValue> {
    let runtime = script_runtime.map(JsRuntime);
    output(
        &core::decide(
            &value(&compiled)?,
            &value(&input)?,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
        .map_err(error)?,
    )
}
#[wasm_bindgen(js_name = resume)]
pub fn resume(
    compiled: JsValue,
    state: JsValue,
    replies: JsValue,
    script_runtime: Option<js_sys::Function>,
) -> Result<JsValue, JsValue> {
    let runtime = script_runtime.map(JsRuntime);
    output(
        &core::resume(
            &value(&compiled)?,
            &value(&state)?,
            &value(&replies)?,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
        .map_err(error)?,
    )
}

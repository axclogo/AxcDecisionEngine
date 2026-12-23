use ::axc_decision_engine as core;
use pyo3::PyTypeInfo;
use pyo3::create_exception;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::Value;

create_exception!(axc_decision_engine, EngineInputError, PyValueError);

fn value_error(error: impl std::fmt::Display) -> PyErr {
    core_error(core::EngineError::input("snapshotShape", error.to_string()))
}
fn to_value(value: &Bound<'_, PyAny>) -> PyResult<Value> {
    let text: String = value
        .py()
        .import("json")?
        .call_method1("dumps", (value,))?
        .extract()?;
    let value = serde_json::from_str(&text).map_err(value_error)?;
    Ok(normalize_numbers(value))
}

fn normalize_numbers(value: Value) -> Value {
    match value {
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                Value::Number(number)
            } else {
                number
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .and_then(serde_json::Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }
        }
        Value::Array(values) => Value::Array(values.into_iter().map(normalize_numbers).collect()),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(key, value)| (key, normalize_numbers(value)))
                .collect(),
        ),
        other => other,
    }
}
fn from_value(py: Python<'_>, value: &impl serde::Serialize) -> PyResult<Py<PyAny>> {
    let text = serde_json::to_string(value).map_err(value_error)?;
    Ok(py.import("json")?.call_method1("loads", (text,))?.unbind())
}
fn core_error(error: core::EngineError) -> PyErr {
    Python::attach(|py| {
        let payload = serde_json::to_string(&error.json()).expect("engine error is serializable");
        let exception = PyErr::from_type(EngineInputError::type_object(py).clone(), (payload,));
        let value = exception.value(py);
        if let Err(error) = value
            .setattr("kind", error.kind.clone())
            .and_then(|_| value.setattr("code", error.code.clone()))
            .and_then(|_| value.setattr("detail", error.detail.clone()))
        {
            return error;
        }
        exception
    })
}


struct PyRuntime(Py<PyAny>);
impl core::ScriptRuntime for PyRuntime {
    fn run(
        &self,
        code: &str,
        input: &Value,
        timeout_ms: u64,
    ) -> Result<core::ScriptOutcome, String> {
        Python::attach(|py| {
            let code = pyo3::types::PyString::new(py, code).unbind();
            let input = from_value(py, input).map_err(|e| e.to_string())?;
            let result = self
                .0
                .bind(py)
                .call1((code, input, timeout_ms))
                .map_err(|e| e.to_string())?;
            let result = to_value(&result).map_err(|e| e.to_string())?;
            Ok(core::ScriptOutcome::from_reply(&result))
        })
    }
}

#[pyfunction]
fn validate_host(py: Python<'_>, host: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    from_value(py, &core::validate_host(&to_value(host)?))
}
#[pyfunction]
fn validate_variable(
    py: Python<'_>,
    def: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    let (def, host, variables) = (to_value(def)?, to_value(host)?, to_value(variables)?);
    core::validate_variable(&def, &host, &variables)
        .map(|value| from_value(py, &value))
        .map_err(core_error)?
}
#[pyfunction]
fn variable_dependencies(
    py: Python<'_>,
    def: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    core::variable_dependencies(&to_value(def)?, &to_value(host)?, &to_value(variables)?)
        .map(|value| from_value(py, &value))
        .map_err(core_error)?
}
#[pyfunction]
fn strategy_dependencies(
    py: Python<'_>,
    strategy: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    core::strategy_dependencies(
        &to_value(strategy)?,
        &to_value(host)?,
        &to_value(variables)?,
    )
    .map(|value| from_value(py, &value))
    .map_err(core_error)?
}
#[pyfunction]
fn definition_hash(def: &Bound<'_, PyAny>) -> PyResult<String> {
    Ok(core::definition_hash(&to_value(def)?))
}
#[pyfunction]
fn variable_json_schema(host: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = host.py();
    core::variable_json_schema(&to_value(host)?)
        .map(|value| from_value(py, &value))
        .map_err(core_error)?
}
#[pyfunction]
fn build_catalog(
    py: Python<'_>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
    event_code: &str,
    earlier_strategies: Vec<String>,
) -> PyResult<Py<PyAny>> {
    core::build_catalog(
        &to_value(host)?,
        &to_value(variables)?,
        event_code,
        &earlier_strategies,
    )
    .map(|value| from_value(py, &value))
    .map_err(core_error)?
}
#[pyfunction(name = "default_max_lag")]
fn default_max_lag(def: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let py = def.py();
    let result = core::default_max_lag(&to_value(def)?);
    match result {
        Some(v) => from_value(py, &v),
        None => Ok(py.None()),
    }
}
#[pyfunction]
fn trend_from_series(
    py: Python<'_>,
    algorithm: &str,
    points: Vec<f64>,
    thresholds: &Bound<'_, PyAny>,
    min_total: i64,
) -> PyResult<Py<PyAny>> {
    core::trend_from_series(algorithm, &points, &to_value(thresholds)?, min_total)
        .map(|v| from_value(py, &v))
        .map_err(core_error)?
}
#[pyfunction]
fn trend_from_periods(
    py: Python<'_>,
    current: f64,
    previous: f64,
    thresholds: &Bound<'_, PyAny>,
    min_total: i64,
) -> PyResult<Py<PyAny>> {
    core::trend_from_periods(current, previous, &to_value(thresholds)?, min_total)
        .map(|v| from_value(py, &v))
        .map_err(core_error)?
}
#[pyfunction(signature = (def, host, variables, script_runtime=None))]
fn run_variable_tests(
    py: Python<'_>,
    def: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
    script_runtime: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let runtime = script_runtime.map(PyRuntime);
    let (def, host, variables) = (to_value(def)?, to_value(host)?, to_value(variables)?);
    let result = py.detach(|| {
        core::run_variable_tests(
            &def,
            &host,
            &variables,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
    });
    result.map(|v| from_value(py, &v)).map_err(core_error)?
}
#[pyfunction]
fn validate_decision_set(
    py: Python<'_>,
    set: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    core::validate_decision_set(&to_value(set)?, &to_value(host)?, &to_value(variables)?)
        .map(|value| from_value(py, &value))
        .map_err(core_error)?
}
#[pyfunction]
fn compile(
    py: Python<'_>,
    set: &Bound<'_, PyAny>,
    host: &Bound<'_, PyAny>,
    variables: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    core::compile(&to_value(set)?, &to_value(host)?, &to_value(variables)?)
        .map(|v| from_value(py, &v))
        .map_err(core_error)?
}
#[pyfunction]
fn plan(
    py: Python<'_>,
    compiled: &Bound<'_, PyAny>,
    event_code: &str,
    event_id: &str,
    event_record: &Bound<'_, PyAny>,
) -> PyResult<Py<PyAny>> {
    core::plan(
        &to_value(compiled)?,
        event_code,
        event_id,
        &to_value(event_record)?,
    )
    .map(|v| from_value(py, &v))
    .map_err(core_error)?
}
#[pyfunction(signature = (compiled, input, script_runtime=None))]
fn decide(
    py: Python<'_>,
    compiled: &Bound<'_, PyAny>,
    input: &Bound<'_, PyAny>,
    script_runtime: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let runtime = script_runtime.map(PyRuntime);
    let (compiled, input) = (to_value(compiled)?, to_value(input)?);
    let result = py.detach(|| {
        core::decide(
            &compiled,
            &input,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
    });
    result.map(|v| from_value(py, &v)).map_err(core_error)?
}
#[pyfunction(signature = (compiled, state, replies, script_runtime=None))]
fn resume(
    py: Python<'_>,
    compiled: &Bound<'_, PyAny>,
    state: &Bound<'_, PyAny>,
    replies: &Bound<'_, PyAny>,
    script_runtime: Option<Py<PyAny>>,
) -> PyResult<Py<PyAny>> {
    let runtime = script_runtime.map(PyRuntime);
    let (compiled, state, replies) = (to_value(compiled)?, to_value(state)?, to_value(replies)?);
    let result = py.detach(|| {
        core::resume(
            &compiled,
            &state,
            &replies,
            runtime.as_ref().map(|r| r as &dyn core::ScriptRuntime),
        )
    });
    result.map(|v| from_value(py, &v)).map_err(core_error)?
}

#[pymodule]
fn axc_decision_engine(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add(
        "EngineInputError",
        EngineInputError::type_object(m.py()).clone(),
    )?;
    m.add("PROTOCOL_VERSION", core::PROTOCOL_VERSION)?;
    m.add(
        "PROTOCOL_CONSTANTS",
        from_value(m.py(), &core::protocol_constants())?,
    )?;
    m.add_function(wrap_pyfunction!(validate_host, m)?)?;
    m.add_function(wrap_pyfunction!(validate_variable, m)?)?;
    m.add_function(wrap_pyfunction!(variable_dependencies, m)?)?;
    m.add_function(wrap_pyfunction!(strategy_dependencies, m)?)?;
    m.add_function(wrap_pyfunction!(definition_hash, m)?)?;
    m.add_function(wrap_pyfunction!(variable_json_schema, m)?)?;
    m.add_function(wrap_pyfunction!(build_catalog, m)?)?;
    m.add_function(wrap_pyfunction!(default_max_lag, m)?)?;
    m.add_function(wrap_pyfunction!(trend_from_series, m)?)?;
    m.add_function(wrap_pyfunction!(trend_from_periods, m)?)?;
    m.add_function(wrap_pyfunction!(run_variable_tests, m)?)?;
    m.add_function(wrap_pyfunction!(validate_decision_set, m)?)?;
    m.add_function(wrap_pyfunction!(compile, m)?)?;
    m.add_function(wrap_pyfunction!(plan, m)?)?;
    m.add_function(wrap_pyfunction!(decide, m)?)?;
    m.add_function(wrap_pyfunction!(resume, m)?)?;
    Ok(())
}

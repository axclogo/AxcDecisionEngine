//! Deterministic, I/O-free decision engine. All public bindings share this core.
mod cel;
mod engine;
mod host;
mod protocol;
#[cfg(feature = "quickjs")]
mod runtime;
mod trend;
mod variable;

pub use cel::*;
pub use engine::*;
pub use host::*;
pub use protocol::*;
#[cfg(feature = "quickjs")]
pub use runtime::*;
pub use trend::*;
pub use variable::*;

use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub enum ScriptOutcome {
    Ok { value: Value, elapsed_ms: u64 },
    Error { error: String, elapsed_ms: u64 },
    Timeout { elapsed_ms: u64 },
}
impl ScriptOutcome {
    /// Parses a binding host's `{status, value/error, elapsedMs}` reply.
    /// `elapsedMs` is rounded up; negative or non-numeric values count as 0.
    pub fn from_reply(reply: &Value) -> Self {
        let elapsed_ms = reply["elapsedMs"]
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(|value| value.ceil().min(u64::MAX as f64) as u64)
            .unwrap_or(0);
        match reply["status"].as_str() {
            Some("ok") => Self::Ok {
                value: reply["value"].clone(),
                elapsed_ms,
            },
            Some("timeout") => Self::Timeout { elapsed_ms },
            _ => Self::Error {
                error: reply["error"]
                    .as_str()
                    .unwrap_or("script runtime error")
                    .into(),
                elapsed_ms,
            },
        }
    }
}
/// Host-provided synchronous sandbox. The engine never creates a runtime implicitly.
pub trait ScriptRuntime: Send + Sync {
    fn run(&self, code: &str, input: &Value, timeout_ms: u64) -> Result<ScriptOutcome, String>;
}

/// Validated host directory and saved variable definitions. No mutable or cross-request state.
#[derive(Clone, Debug)]
pub struct Context {
    pub host: Value,
    pub variables: Vec<Value>,
    pub defs: BTreeMap<String, Value>,
}
impl Context {
    pub fn new(host: &Value, variables: &Value) -> Result<Self, EngineError> {
        host::validate_context(host, variables)
    }
    pub fn def(&self, code: &str) -> Option<&Value> {
        self.defs.get(code)
    }
    pub fn event_fields(&self, event: &str) -> Vec<String> {
        self.host["events"][event]["fields"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }
    pub fn catalog(&self, event: &str, earlier: &[String]) -> Value {
        host::build_catalog_inner(
            &self.host,
            &Value::Array(self.variables.clone()),
            event,
            earlier,
        )
    }
    pub fn available(&self, code: &str, event: &str) -> bool {
        host::variable_available(
            &self.host,
            &Value::Array(self.variables.clone()),
            code,
            event,
        )
    }
    pub fn variable_type(&self, code: &str) -> Option<Value> {
        variable::output_type(self.def(code)?, &self.host).ok()
    }
    pub fn validate(&self) -> Result<(), EngineError> {
        let mut issues = host::validate_host(&self.host);
        let mut codes = std::collections::BTreeSet::new();
        for def in &self.variables {
            if let Some(code) = def["code"].as_str()
                && !codes.insert(code)
            {
                issues.push(crate::issue1(
                    "duplicate",
                    vec![axc_eval::PathItem::Key("code".into())],
                    "value",
                    def["code"].clone(),
                ));
            }
        }
        for def in &self.variables {
            // Saved definitions are validated as a catalog: omit the current code so
            // editing an existing definition is not mistaken for creating a duplicate.
            let others = Value::Array(
                self.variables
                    .iter()
                    .filter(|other| other["code"] != def["code"])
                    .cloned()
                    .collect(),
            );
            issues.extend(variable::validate_variable_inner(def, &self.host, &others));
        }
        if issues.is_empty() {
            Ok(())
        } else {
            sort_issues(&mut issues);
            Err(EngineError::input(
                "definitionsInvalid",
                canonical_json(&Value::Array(issues)),
            ))
        }
    }
}

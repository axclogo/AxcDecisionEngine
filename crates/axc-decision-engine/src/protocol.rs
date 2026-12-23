//! Protocol primitives shared by validation and execution.
use axc_eval::{AxcError, Issue as AxcIssue, PathItem};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

pub const PROTOCOL_VERSION: u32 = 1;
pub const TIME_UNITS: [&str; 8] = [
    "second", "minute", "hour", "day", "week", "month", "quarter", "year",
];
pub const WINDOW_TYPES: [&str; 4] = ["near", "current", "previous", "unbounded"];
pub const TREND_ALGORITHMS: [&str; 5] = ["mom", "yoy", "half", "slope", "streak"];
pub const TREND_CATEGORIES: [&str; 4] = ["up", "down", "flat", "insufficient"];
pub const OUTPUT_TYPES: [&str; 6] = ["string", "number", "boolean", "date", "datetime", "array"];
pub const CEL_RESERVED: [&str; 21] = [
    "true",
    "false",
    "null",
    "in",
    "as",
    "break",
    "const",
    "continue",
    "else",
    "for",
    "function",
    "if",
    "import",
    "let",
    "loop",
    "package",
    "namespace",
    "return",
    "var",
    "void",
    "while",
];
pub fn limits() -> Value {
    json!({
        "codeMin": 2, "codeMax": 64, "nameMax": 32, "descriptionMax": 64,
        "eventCount": [1, 10], "groupByCount": [1, 5], "testCount": [1, 20], "scriptInputs": [1, 20],
        "expressionLength": 2000, "scriptLength": 20000, "strategyNameMax": 100, "strategyDescriptionMax": 200,
        "strategyPriority": [1, 9999], "branches": [1, 10],
        "fieldLength": 64, "timeoutMs": [1, 1000], "near": {"second":3600,"minute":1440,"hour":720,"day":366,"week":104,"month":24,"quarter":8,"year":5}
    })
}

pub fn protocol_constants() -> Value {
    json!({
        "timeUnits": TIME_UNITS, "windowTypes": WINDOW_TYPES,
        "trendAlgorithms": TREND_ALGORITHMS, "trendCategories": TREND_CATEGORIES,
        "seriesPoints": {"min": 4, "max": 366}, "outputTypes": OUTPUT_TYPES,
        "limits": limits(), "celReserved": CEL_RESERVED
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError {
    pub kind: String,
    pub code: String,
    pub detail: String,
}
impl EngineError {
    pub fn new(kind: &str, code: &str, detail: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            code: code.into(),
            detail: detail.into(),
        }
    }
    pub fn input(code: &str, detail: impl Into<String>) -> Self {
        Self::new("engineInput", code, detail)
    }
    pub fn json(&self) -> Value {
        json!({"kind": self.kind, "code": self.code, "detail": self.detail})
    }
}
impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}
impl std::error::Error for EngineError {}
impl From<AxcError> for EngineError {
    fn from(value: AxcError) -> Self {
        Self::input("setInvalid", value.to_string())
    }
}

pub fn issue(code: &str, path: Vec<PathItem>, params: Value) -> Value {
    let params = params.as_object().cloned().unwrap_or_default();
    json!({"code": code, "path": path, "params": params})
}
pub fn issue1(code: &str, path: Vec<PathItem>, key: &str, value: Value) -> Value {
    issue(code, path, json!({key: value}))
}
pub fn axc_issues(error: AxcError, prefix: Vec<PathItem>) -> Vec<Value> {
    let issues = match error {
        AxcError::ConditionInvalid { issues } | AxcError::DecisionInvalid { issues } => issues,
        other => {
            return vec![issue(
                "expressionSyntax",
                prefix,
                json!({"detail": other.to_string()}),
            )];
        }
    };
    issues
        .into_iter()
        .map(|i: AxcIssue| {
            let mut path = prefix.clone();
            path.extend(i.path);
            json!({"code": i.code, "path": path, "params": i.params.unwrap_or_default()})
        })
        .collect()
}
fn utf16_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}
fn path_cmp(a: &Value, b: &Value) -> Ordering {
    let (Some(a), Some(b)) = (a.as_array(), b.as_array()) else {
        return Ordering::Equal;
    };
    for (a, b) in a.iter().zip(b) {
        let order = match (a, b) {
            (Value::Number(a), Value::Number(b)) => a
                .as_f64()
                .unwrap_or(0.0)
                .partial_cmp(&b.as_f64().unwrap_or(0.0))
                .unwrap_or(Ordering::Equal),
            (Value::String(a), Value::String(b)) => a.cmp(b),
            (Value::Number(_), _) => Ordering::Less,
            (_, Value::Number(_)) => Ordering::Greater,
            _ => canonical_value(a).cmp(&canonical_value(b)),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}
pub fn sort_issues(issues: &mut Vec<Value>) {
    issues.sort_by(|a, b| {
        path_cmp(&a["path"], &b["path"])
            .then_with(|| a["code"].as_str().cmp(&b["code"].as_str()))
            .then_with(|| canonical_value(&a["params"]).cmp(&canonical_value(&b["params"])))
    });
    issues.dedup_by(|a, b| a == b);
}
/// RFC 8785 canonical JSON. serde_json's shortest-roundtrip numeric output is used;
/// integral doubles are emitted without a fractional suffix, as required by JCS.
pub fn canonical_json(value: &impl serde::Serialize) -> String {
    let value = serde_json::to_value(value).expect("protocol values are JSON serializable");
    canonical_value(&value)
}
fn canonical_value(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| utf16_cmp(a.0, b.0));
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(k, v)| format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap(),
                        canonical_value(v)
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical_value)
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Number(n) => n
            .as_f64()
            .filter(|value| value.is_finite())
            .map(ecmascript_number)
            .unwrap_or_else(|| "null".into()),
        _ => serde_json::to_string(value).unwrap(),
    }
}
pub fn definition_hash(def: &Value) -> String {
    hex(&Sha256::digest(
        canonical_json(&json!({"kind": def["kind"], "spec": def["spec"]})).as_bytes(),
    ))
}
pub fn sha(value: &Value) -> String {
    hex(&Sha256::digest(canonical_json(value).as_bytes()))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn integer(value: &Value) -> Option<i64> {
    let n = value.as_f64()?;
    if n.fract() == 0.0 && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
        Some(n as i64)
    } else {
        None
    }
}
pub fn is_integer(value: &Value) -> bool {
    integer(value).is_some()
}
pub fn unit_seconds(unit: &str) -> Option<f64> {
    Some(match unit {
        "second" => 1.0,
        "minute" => 60.0,
        "hour" => 3600.0,
        "day" => 86400.0,
        "week" => 604800.0,
        "month" => 2592000.0,
        "quarter" => 7776000.0,
        "year" => 31536000.0,
        _ => return None,
    })
}
pub fn duration_seconds(value: &Value) -> Option<f64> {
    let count = value["count"].as_f64()?;
    unit_seconds(value["unit"].as_str()?).map(|u| u * count)
}
pub fn expected(values: &[&str]) -> String {
    values.join("|")
}

/// Parse the guide's RFC 3339 profile: a timezone is mandatory, a space cannot
/// replace `T`, and fractional seconds may contain at most three digits.
pub(crate) fn parse_rfc3339(text: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || !matches!(bytes.get(10), Some(b'T' | b't')) {
        return None;
    }
    if let Some(dot) = text.find('.') {
        let fraction = &text[dot + 1..];
        let digits = fraction.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 3 {
            return None;
        }
    }
    chrono::DateTime::parse_from_rfc3339(text).ok()
}

/// Shortest-roundtrip digits formatted with ECMAScript Number::toString thresholds.
fn ecmascript_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    use std::fmt::Write;
    let mut buffer = ryu::Buffer::new();
    let raw = buffer.format_finite(value);
    let negative = raw.starts_with('-');
    let raw = raw.trim_start_matches('-');
    let (mantissa, explicit_exp) = raw
        .split_once(['e', 'E'])
        .map(|(m, e)| (m, e.parse::<i32>().unwrap()))
        .unwrap_or((raw, 0));
    let mut digits = mantissa.replace('.', "");
    let mut point = mantissa.find('.').unwrap_or(mantissa.len()) as i32;
    let leading_zeros = digits.len() - digits.trim_start_matches('0').len();
    if leading_zeros > 0 {
        digits.drain(..leading_zeros);
        point -= leading_zeros as i32;
    }
    let digits = digits.trim_end_matches('0');
    let k = point - 1 + explicit_exp;
    let n = digits.len() as i32;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if !(-6..21).contains(&k) {
        out.push(digits.as_bytes()[0] as char);
        if n > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        write!(out, "e{}{}", if k >= 0 { "+" } else { "" }, k).unwrap();
    } else if k >= 0 {
        if n <= k + 1 {
            out.push_str(digits);
            out.push_str(&"0".repeat((k + 1 - n) as usize));
        } else {
            out.push_str(&digits[..(k as usize + 1)]);
            out.push('.');
            out.push_str(&digits[(k as usize + 1)..]);
        }
    } else {
        out.push_str("0.");
        out.push_str(&"0".repeat((-k - 1) as usize));
        out.push_str(digits);
    }
    out
}

pub fn valid_code(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|s| valid_code_syntax(s) && !CEL_RESERVED.contains(&s))
}

pub fn valid_code_syntax(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && (2..=64).contains(&value.chars().count())
        && chars.all(|char| char.is_ascii_lowercase() || char.is_ascii_digit() || char == '_')
}

#[cfg(test)]
mod issue_tests {
    use super::*;

    #[test]
    fn issue_and_engine_error_shapes_are_stable() {
        let value = issue1(
            "type",
            vec![PathItem::Index(0usize)],
            "expected",
            json!("integer"),
        );
        assert_eq!(value["params"], json!({"expected":"integer"}));
        assert_eq!(value["path"], json!([0]));
        let error = EngineError::input("snapshotShape", "bad input");
        assert_eq!(
            error.json(),
            json!({"kind":"engineInput","code":"snapshotShape","detail":"bad input"})
        );
    }
}

#[cfg(test)]
mod number_tests {
    use super::*;

    #[test]
    fn ecmascript_number_boundaries_match_jcs() {
        assert_eq!(ecmascript_number(0.0), "0");
        assert_eq!(ecmascript_number(-0.0), "0");
        assert_eq!(ecmascript_number(1e-6), "0.000001");
        assert_eq!(ecmascript_number(1e-7), "1e-7");
        assert_eq!(ecmascript_number(1e20), "100000000000000000000");
        assert_eq!(ecmascript_number(1e21), "1e+21");
        assert_eq!(ecmascript_number(-1.25), "-1.25");
        assert_eq!(ecmascript_number(100.01), "100.01");
    }
}
#[cfg(test)]
mod tests;

//! The database-only part of the radio pages (`src/features/rigs/`): channel profiles and whether an entry fits one
//! (`fit`), CHIRP CSV (`chirp`), a library entry's fields (`memory`), antenna sweeps (`lab`) and the text of
//! JavaScript values and JSON, which the stored columns and the answers must match byte for byte.

pub mod chirp;
pub mod fit;
pub mod lab;
pub mod memory;
pub mod vbank;

use crate::jsutil;
use crate::log::{is_index_key, js_string};
use serde_json::{Map, Value};

/// Why a request is not carried out.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// HTTP 400 with the reason (`Bad`, `VBankError`, `ProfileError` of the TypeScript).
    Bad(String),
    /// This server cannot answer it exactly as the TypeScript server would: nothing may be kept, pass it on.
    Forward,
}

pub fn bad<T>(m: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal::Bad(m.into()))
}

/// The largest whole number JavaScript holds exactly; node:sqlite refuses to read a larger integer.
pub const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

/// JavaScript truthiness of a number.
pub fn truthy_f(n: f64) -> bool {
    n != 0.0 && !n.is_nan()
}

/// `Number(v)`.
pub fn js_number(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => jsutil::number(s),
        Value::Array(_) => jsutil::number(&js_string(v)),
        Value::Object(_) => f64::NAN,
    }
}

/// `String(n)`.
pub fn ns(n: f64) -> String {
    jsutil::number_to_string(n)
}

/// `n.toFixed(d)`, which from 1e21 on is `String(n)`.
pub fn fixed(n: f64, d: usize) -> String {
    if n.abs() >= 1e21 {
        ns(n)
    } else {
        jsutil::to_fixed(n, d)
    }
}

/// The first `max` UTF-16 units.
pub fn cut(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        jsutil::slice16(s, 0, max)
    }
}

/// `str(v, max)`: undefined and null are '', else `String(v).trim().slice(0, max)`.
pub fn text(v: Option<&Value>, max: usize) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(v) => cut(jsutil::trim(&js_string(v)), max),
    }
}

/// `nameText(v, max)`: a name is text; a number, a list or an object is refused.
pub fn name_text(v: Option<&Value>, max: usize) -> Result<String, Refusal> {
    match v {
        None | Some(Value::Null | Value::String(_)) => Ok(text(v, max)),
        Some(_) => bad("name must be text"),
    }
}

/// `num(v)`: undefined, null and '' are null; anything `Number` does not make finite is refused.
pub fn num(v: Option<&Value>) -> Result<Option<f64>, Refusal> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() => Ok(None),
        Some(v) => {
            let n = js_number(v);
            if n.is_finite() {
                Ok(Some(n))
            } else {
                bad(format!("not a number: {}", js_string(v)))
            }
        }
    }
}

/// A character `\s` matches in a JavaScript regular expression.
pub fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `s.replace(/\s+/g, ' ')`.
pub fn collapse_space(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut run = false;
    for c in s.chars() {
        if is_space(c) {
            if !run {
                out.push(' ');
            }
            run = true;
        } else {
            out.push(c);
            run = false;
        }
    }
    out
}

/// The members of an object in JavaScript's order: array index keys by number, then the rest as inserted.
pub fn entries(m: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut idx: Vec<(&String, &Value)> = m.iter().filter(|(k, _)| is_index_key(k)).collect();
    idx.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
    idx.extend(m.iter().filter(|(k, _)| !is_index_key(k)));
    idx
}

/// `JSON.stringify(v)`.
pub fn stringify(v: &Value) -> String {
    let mut out = String::new();
    write(v, &mut out);
    out
}

fn write(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let f = n.as_f64().unwrap_or(f64::NAN);
            if f.is_finite() {
                out.push_str(&ns(f));
            } else {
                out.push_str("null");
            }
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap_or_default()),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(x, out);
            }
            out.push(']');
        }
        Value::Object(m) => {
            out.push('{');
            for (i, (k, x)) in entries(m).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).unwrap_or_default());
                out.push(':');
                write(x, out);
            }
            out.push('}');
        }
    }
}

/// Keys and strings a request body may hold that JavaScript treats in a way this port does not: names every object
/// already has (`toString` turns `String(v)` into a TypeError, `__proto__` sets no property), and NUL, which
/// node:sqlite cuts a stored text at.
pub fn unusual(v: &Value) -> bool {
    const OWN: [&str; 12] = [
        "__proto__",
        "__defineGetter__",
        "__defineSetter__",
        "__lookupGetter__",
        "__lookupSetter__",
        "constructor",
        "hasOwnProperty",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toLocaleString",
        "toString",
        "valueOf",
    ];
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(a) => a.iter().any(unusual),
        Value::Object(m) => m
            .iter()
            .any(|(k, x)| OWN.contains(&k.as_str()) || k.contains('\0') || unusual(x)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn json_text_as_javascript_writes_it() {
        let v = json!({"b": 14.0, "10": 1e-7, "2": [0.000001, -0.0, 1e21], "a": "é\u{1f}\n"});
        assert_eq!(
            stringify(&v),
            "{\"2\":[0.000001,0,1e+21],\"10\":1e-7,\"b\":14,\"a\":\"é\\u001f\\n\"}"
        );
    }

    #[test]
    fn numbers_from_values() {
        assert_eq!(js_number(&json!(null)), 0.0);
        assert_eq!(js_number(&json!(true)), 1.0);
        assert_eq!(js_number(&json!([])), 0.0);
        assert_eq!(js_number(&json!(["5"])), 5.0);
        assert!(js_number(&json!({})).is_nan());
        assert_eq!(num(Some(&json!(""))), Ok(None));
        assert_eq!(
            num(Some(&json!("x"))),
            Err(Refusal::Bad("not a number: x".into()))
        );
    }
}

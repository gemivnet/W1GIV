//! JSON written as `JSON.stringify` writes it (numbers as JavaScript prints them, whole ones without `.0`, NaN and
//! infinities as `null`, `0.000001` not `1e-6`), and the conversions JavaScript does to a parsed JSON value.

use super::{R, Stop};
use crate::jsutil;
use crate::log::{js_key_order, js_string};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl From<f64> for J {
    fn from(n: f64) -> J {
        J::Num(n)
    }
}
impl From<i64> for J {
    fn from(n: i64) -> J {
        J::Num(n as f64)
    }
}
impl From<bool> for J {
    fn from(b: bool) -> J {
        J::Bool(b)
    }
}
impl From<&str> for J {
    fn from(s: &str) -> J {
        J::Str(s.to_string())
    }
}
impl From<String> for J {
    fn from(s: String) -> J {
        J::Str(s)
    }
}
impl<T: Into<J>> From<Option<T>> for J {
    fn from(v: Option<T>) -> J {
        v.map_or(J::Null, Into::into)
    }
}

/// An object in the order given.
pub fn obj<const N: usize>(pairs: [(&str, J); N]) -> J {
    J::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}
/// An array of numbers.
pub fn nums(v: impl IntoIterator<Item = f64>) -> J {
    J::Arr(v.into_iter().map(J::Num).collect())
}

impl J {
    /// A parsed JSON value as `JSON.parse` would hold it: every number a double, index keys first.
    pub fn from_value(v: &Value) -> J {
        match v {
            Value::Null => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Number(n) => J::Num(n.as_f64().unwrap_or(f64::NAN)),
            Value::String(s) => J::Str(s.clone()),
            Value::Array(a) => J::Arr(a.iter().map(J::from_value).collect()),
            Value::Object(m) => J::Obj(
                js_key_order(
                    m.iter()
                        .map(|(k, v)| (k.clone(), J::from_value(v)))
                        .collect(),
                )
                .into_iter()
                .collect(),
            ),
        }
    }

    /// `JSON.stringify(this)`.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            J::Null => out.push_str("null"),
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Num(n) if n.is_finite() => out.push_str(&jsutil::number_to_string(*n)),
            J::Num(_) => out.push_str("null"),
            J::Str(s) => quote(s, out),
            J::Arr(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    v.write(out);
                }
                out.push(']');
            }
            J::Obj(m) => {
                out.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    quote(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn quote(s: &str, out: &mut String) {
    // serde_json escapes exactly what JSON.stringify does (a Rust string holds no lone surrogate)
    out.push_str(&serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()));
}

/// The value of a field: `o.k` (None is `undefined`; anything that is not an object has no fields).
pub fn get<'a>(o: &'a Value, k: &str) -> Option<&'a Value> {
    o.as_object().and_then(|m| m.get(k))
}

/// `Number(v)` for `undefined` and the plain values. An array or object would go through its own text: not copied.
pub fn number(v: Option<&Value>) -> R<f64> {
    Ok(match v {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(s)) => jsutil::number(s),
        Some(_) => return Err(Stop::Unsupported),
    })
}

/// `String(v ?? default)` for the plain values.
pub fn string_or(v: Option<&Value>, default: &str) -> R<String> {
    Ok(match v {
        None | Some(Value::Null) => default.to_string(),
        Some(v @ (Value::Bool(_) | Value::Number(_) | Value::String(_))) => js_string(v),
        Some(_) => return Err(Stop::Unsupported),
    })
}

/// `String(v)` for `undefined` and the plain values.
pub fn string(v: Option<&Value>) -> R<String> {
    match v {
        None => Ok("undefined".into()),
        Some(Value::Null) => Ok("null".into()),
        v => string_or(v, ""),
    }
}

/// `s.slice(0, n)`; a cut through a surrogate pair would leave half a character, which only JavaScript can hold.
pub fn cut(s: &str, n: usize) -> R<String> {
    let mut units = 0;
    for (i, c) in s.char_indices() {
        if units == n {
            return Ok(s[..i].to_string());
        }
        units += c.len_utf16();
        if units > n {
            return Err(Stop::Unsupported);
        }
    }
    Ok(s.to_string())
}

/// `Math.min(a, b)` (NaN wins).
pub fn min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}
/// `Math.max(a, b)` (NaN wins).
pub fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// `x | 0`: the low 32 bits of the whole part; NaN and the infinities are 0.
pub fn to_int32(x: f64) -> i32 {
    if !x.is_finite() {
        return 0;
    }
    (x.trunc() % 4_294_967_296.0) as i64 as u32 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_javascripts() {
        let v = obj([
            ("a", J::Num(1e-6)),
            ("b", J::Num(-0.0)),
            ("c", J::Num(f64::NAN)),
            ("d", J::from("x\u{1}\n\"")),
        ]);
        assert_eq!(
            v.text(),
            r#"{"a":0.000001,"b":0,"c":null,"d":"x\u0001\n\""}"#
        );
        let p: Value = serde_json::from_str(r#"{"b":1.0,"10":2,"2":3}"#).unwrap();
        assert_eq!(J::from_value(&p).text(), r#"{"2":3,"10":2,"b":1}"#);
        assert_eq!(to_int32(f64::INFINITY), 0);
        assert_eq!(to_int32(4_294_967_299.5), 3);
    }
}

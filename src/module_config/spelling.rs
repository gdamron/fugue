//! Telling two JSON values apart by their numbers, not by how a whole
//! number is spelled (`1.0` or `1`): a client that parses a document and
//! writes it again respells them, and a reader reads both alike.

use super::numbers::exact_whole;
use serde_json::Value;

/// Whether `a` and `b` are one structure whose numbers are the same however
/// each is spelled: a whole number written as a float (`1.0`) is the
/// integer (`1`), which is how a client that parses JSON and writes it
/// again, any JavaScript one, spells it. So a document that went through
/// such a client rebuilds nothing. Every other value compares as written.
pub(crate) fn same_spelled(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y || matches!((exact_whole(a), exact_whole(b)), (Some(a), Some(b)) if a == b)
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same_spelled(a, b))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && (x.iter()).all(|(key, a)| y.get(key).is_some_and(|b| same_spelled(a, b)))
        }
        _ => a == b,
    }
}

/// `value` with every whole number spelled as an integer: two values are
/// [`same_spelled`] exactly when these are equal, so a hash of one tells
/// the same.
pub(crate) fn spelled_whole(mut value: Value) -> Value {
    fn respell(value: &mut Value) {
        match value {
            Value::Number(number) if number.is_f64() => {
                if let Some(whole) = exact_whole(value).and_then(|whole| i64::try_from(whole).ok())
                {
                    *value = Value::from(whole);
                }
            }
            Value::Array(items) => items.iter_mut().for_each(respell),
            Value::Object(map) => map.values_mut().for_each(respell),
            _ => {}
        }
    }
    respell(&mut value);
    value
}

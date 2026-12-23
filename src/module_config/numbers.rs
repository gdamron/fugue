//! What a JSON value reads as when a number is asked for.

use serde_json::Value;
use std::fmt;

/// The largest whole number every float spelling holds exactly.
const EXACT_FLOAT_LIMIT: f64 = 9_007_199_254_740_992.0; // 2^53

/// An integer type a config key can be read as.
pub trait ConfigInt: Copy {
    /// The type's smallest value.
    const MIN: i128;
    /// The type's largest value.
    const MAX: i128;
    /// Converts a value already checked to lie in `MIN..=MAX`.
    fn from_checked(value: i128) -> Self;
}

macro_rules! config_int {
    ($($int:ty),*) => {$(
        impl ConfigInt for $int {
            const MIN: i128 = <$int>::MIN as i128;
            const MAX: i128 = <$int>::MAX as i128;
            fn from_checked(value: i128) -> Self {
                value as $int
            }
        }
    )*};
}

config_int!(u8, u16, u32, u64, usize, i8, i16, i32, i64);

/// Why a JSON value is not what a key expects. Displays as
/// `expects {expected}, got {got}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberRefusal {
    /// What the key expects, e.g. `a finite number`.
    pub expected: String,
    /// The value as written (cut short when long).
    pub got: String,
}

impl NumberRefusal {
    pub(super) fn new(expected: impl Into<String>, value: &Value) -> Self {
        let got = written(value);
        let expected = expected.into();
        Self { expected, got }
    }
}

impl fmt::Display for NumberRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expects {}, got {}", self.expected, self.got)
    }
}

/// Reads `value` as a whole number over the whole range of `T`.
pub fn whole_number<T: ConfigInt>(value: &Value) -> Result<T, NumberRefusal> {
    whole_number_in(value, T::MIN, T::MAX)
}

/// Reads `value` as a whole number from `min` to `max` (within `T`'s
/// range): a JSON integer, or a float that is exactly whole, in range and
/// no larger than 2^53.
pub fn whole_number_in<T: ConfigInt>(
    value: &Value,
    min: i128,
    max: i128,
) -> Result<T, NumberRefusal> {
    let (min, max) = (min.max(T::MIN), max.min(T::MAX));
    if let Some(whole) = exact_whole(value).filter(|whole| (min..=max).contains(whole)) {
        return Ok(T::from_checked(whole));
    }
    let mut expected = format!("a whole number from {min} to {max}");
    let float = value.as_f64().filter(|_| value.is_f64());
    if float.is_some_and(|float| {
        float.abs() > EXACT_FLOAT_LIMIT && float >= min as f64 && float <= max as f64
    }) {
        expected.push_str(", written as an integer beyond 2^53");
    }
    Err(NumberRefusal::new(expected, value))
}

/// `value` as the whole number an integer key reads it as, before its
/// range: a JSON integer, or a float that is exactly whole and no larger
/// than 2^53.
pub(super) fn exact_whole(value: &Value) -> Option<i128> {
    let Value::Number(number) = value else {
        return None;
    };
    if number.is_f64() {
        let float = number.as_f64()?;
        return (float.fract() == 0.0 && float.abs() <= EXACT_FLOAT_LIMIT).then_some(float as i128);
    }
    number
        .as_i64()
        .map(i128::from)
        .or(number.as_u64().map(i128::from))
}

/// Reads `value` as a number that is finite as an `f32`; one too large for
/// an `f32` would become an infinity.
pub fn finite_f32(value: &Value) -> Result<f32, NumberRefusal> {
    match value.as_f64().map(|number| number as f32) {
        Some(narrowed) if narrowed.is_finite() => Ok(narrowed),
        _ => Err(NumberRefusal::new("a finite number", value)),
    }
}

/// `value` as its JSON, with exponents as people write them (`1e39`, not
/// `1e+39`), cut to about 40 bytes.
fn written(value: &Value) -> String {
    const LIMIT: usize = 40;
    let mut text = match value {
        Value::Number(number) => number.to_string().replace("e+", "e"),
        _ => value.to_string(),
    };
    if text.len() > LIMIT {
        let mut end = LIMIT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

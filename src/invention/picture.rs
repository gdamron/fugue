//! The picture a piece asks a surface to show while it plays.
//!
//! A piece may say in `picture` what its own picture is: a JSON object,
//! such as `{ "scene": "rain-on-glass", "rain": 0.5 }`. What an object means,
//! which scenes there are and what each may set are the surface's to say. The
//! engine keeps the object with the document as it was written and draws
//! nothing.
//!
//! A picture is presentation, like the [layout](super::layout): it builds
//! nothing, a reload that changes only the picture rebuilds nothing, and an
//! older core ignores it and drops it when it saves, so it does not raise the
//! document's `minimum_core_version`. It belongs to the piece it is written
//! in: a piece used inside another as a development keeps its own, and shows
//! none there.
//!
//! What is not an object, or is longer than [`MAX_PICTURE_BYTES`], is refused
//! rather than dropped, naming the limit it breaks. The limit leaves no room
//! for an image or a program in a document.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::json_size::json_bytes;

/// The longest picture, in bytes, as JSON without spaces between its parts.
pub const MAX_PICTURE_BYTES: usize = 4096;

/// What a piece's `picture` says: an object of at most 4,096 bytes as JSON
/// without spaces.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct Picture(Map<String, Value>);

impl Picture {
    /// `value` as a piece's picture, or why it cannot be one.
    pub fn new(value: Value) -> Result<Self, String> {
        let kind = match value {
            Value::Object(fields) => return Self::within_the_limit(fields),
            Value::Null => "null",
            Value::Bool(_) => "true or false",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Array(_) => "a list",
        };
        Err(format!("a `picture` is a JSON object, not {kind}"))
    }

    fn within_the_limit(fields: Map<String, Value>) -> Result<Self, String> {
        match json_bytes(&fields).map_err(|error| error.to_string())? {
            0..=MAX_PICTURE_BYTES => Ok(Self(fields)),
            bytes => Err(format!(
                "a `picture` is at most {MAX_PICTURE_BYTES} bytes as JSON, and this one is {bytes}"
            )),
        }
    }

    /// The object, as the piece wrote it.
    pub fn fields(&self) -> &Map<String, Value> {
        &self.0
    }
}

/// Reads a document's `picture`, refusing one [`Picture::new`] refuses. A
/// `null` is refused too: a piece without a picture leaves the key out.
pub(super) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Picture>, D::Error> {
    Picture::new(Value::deserialize(deserializer)?)
        .map(Some)
        .map_err(serde::de::Error::custom)
}

#[cfg(test)]
#[path = "picture_tests.rs"]
mod tests;

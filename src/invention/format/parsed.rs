//! Reading a document's text, with refusals that name the field at fault.
//!
//! serde_json alone reports a wrong type by line and column, which in a
//! document written on one line is a column near its end. A refusal here
//! starts with the path of the field it is about (`version`,
//! `modules[0].id`, `connections[2].from`), so the writer can find it.

use serde::de::{self, Deserializer, Visitor};

use super::Invention;

/// A format version the reader accepts, shown where a document's version is
/// refused.
pub(super) const ACCEPTED_VERSION: &str = "1.0.0";

/// Parses `json` as a document, naming the path of the field a refusal is
/// about.
pub(super) fn invention(json: &str) -> Result<Invention, serde_json::Error> {
    let mut reader = serde_json::Deserializer::from_str(json);
    let invention: Invention = serde_path_to_error::deserialize(&mut reader).map_err(|error| {
        let path = error.path().to_string();
        let inner = error.into_inner();
        match path.as_str() {
            // A refusal of the document as a whole names nothing more.
            "." | "" => inner,
            _ => de::Error::custom(format!("{path}: {inner}")),
        }
    })?;
    // Nothing but whitespace may follow the document.
    reader.end()?;
    Ok(invention)
}

/// Reads a document's `version`, a string, refusing any other type with a
/// version it accepts.
pub(super) fn version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    struct Version;
    impl Visitor<'_> for Version {
        type Value = String;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "a version string such as \"{ACCEPTED_VERSION}\"")
        }

        fn visit_str<E: de::Error>(self, value: &str) -> Result<String, E> {
            Ok(value.to_string())
        }
    }
    deserializer.deserialize_str(Version)
}

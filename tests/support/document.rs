//! Pieces of an invention document.

// Each test binary includes this file and uses only part of it.
#![allow(dead_code)]

use serde_json::{json, Value};

pub fn conn(from: &str, from_port: &str, to: &str, to_port: &str) -> Value {
    json!({ "from": from, "from_port": from_port, "to": to, "to_port": to_port })
}

/// A connection written `module.port` to `module.port`.
pub fn wire(from: &str, to: &str) -> Value {
    let (from, from_port) = from.split_once('.').unwrap();
    let (to, to_port) = to.split_once('.').unwrap();
    conn(from, from_port, to, to_port)
}

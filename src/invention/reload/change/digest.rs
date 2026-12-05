//! Digests a reload's change names what it was planned against by: the
//! graph (its modules' ids and types and its connections) and the specs of
//! what it changes. Each is computed by a fixed algorithm (64-bit FNV-1a),
//! so two builds of the engine agree on it, and sums the digests of its
//! items where their order does not count.

use std::hash::Hasher;

use serde::{Deserialize, Serialize};

use crate::invention::state::RuntimeState;
use crate::ModuleSpec;

/// A 64-bit digest, carried as hexadecimal text, which JSON carries whole.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Digest(#[serde(with = "hex")] u64);

/// 64-bit FNV-1a.
pub(super) struct Fnv(u64);

impl Hasher for Fnv {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Writes `text` to `hasher`, ended so that two texts never run together.
pub(super) fn text(hasher: &mut Fnv, text: &str) {
    hasher.write(text.as_bytes());
    hasher.write(&[0xff]);
}

/// The digest of one item `write` writes.
pub(super) fn item(write: impl FnOnce(&mut Fnv)) -> u64 {
    let mut hasher = Fnv(0xcbf2_9ce4_8422_2325);
    write(&mut hasher);
    hasher.finish()
}

impl Digest {
    /// The digest of `items`, whatever their order.
    pub(super) fn of_items(items: impl Iterator<Item = u64>) -> Self {
        Self(items.fold(0, u64::wrapping_add))
    }

    /// The graph `state` holds: its modules' ids and types and its
    /// connections, whatever their order. Reads no config.
    pub(crate) fn topology(state: &RuntimeState) -> Self {
        let modules = (state.modules.values()).map(|info| {
            item(|h| {
                h.write_u8(0);
                text(h, &info.id);
                text(h, &info.module_type);
            })
        });
        let connections = state.connections.iter().map(|c| {
            item(|h| {
                h.write_u8(1);
                for part in [&c.from, &c.from_port, &c.to, &c.to_port] {
                    text(h, part);
                }
            })
        });
        Self::of_items(modules.chain(connections))
    }
}

/// Writes `spec` to `hasher`: its id, type, name and config, a config's
/// keys whatever their order.
pub(super) fn spec(hasher: &mut Fnv, spec: &ModuleSpec) {
    text(hasher, &spec.id);
    text(hasher, &spec.module_type);
    text(hasher, spec.name.as_deref().unwrap_or("\u{0}"));
    value(hasher, &spec.config);
}

fn value(hasher: &mut Fnv, value: &serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::Null => hasher.write_u8(0),
        Value::Bool(flag) => hasher.write_u8(if *flag { 2 } else { 1 }),
        Value::Number(number) => {
            hasher.write_u8(3);
            // An integer and a float of the same value write alike.
            hasher.write_u64(number.as_f64().unwrap_or(f64::NAN).to_bits());
        }
        Value::String(string) => {
            hasher.write_u8(4);
            text(hasher, string);
        }
        Value::Array(items) => {
            hasher.write_u8(5);
            hasher.write_u64(items.len() as u64);
            items.iter().for_each(|item| self::value(hasher, item));
        }
        Value::Object(entries) => {
            hasher.write_u8(6);
            let entries = entries.iter().map(|(key, entry)| {
                item(|h| {
                    text(h, key);
                    self::value(h, entry);
                })
            });
            hasher.write_u64(entries.fold(0, u64::wrapping_add));
        }
    }
}

/// A `u64` as hexadecimal text.
mod hex {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:016x}"))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        u64::from_str_radix(&text, 16).map_err(serde::de::Error::custom)
    }
}

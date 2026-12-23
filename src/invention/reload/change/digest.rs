//! The digest a reload's change names the graph it was planned against by:
//! its modules' ids and types and its connections, by a fixed algorithm
//! (64-bit FNV-1a), so two builds of the engine agree on it, summing the
//! digests of its items so that their order does not count.

use std::hash::Hasher;

use serde::{Deserialize, Serialize};

use crate::invention::state::RuntimeState;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invention::builder::InventionBuilder;
    use crate::Invention;
    use serde_json::{json, Value};

    /// The digest of the graph `document` builds.
    fn topology(document: &Value) -> Digest {
        let invention = Invention::from_json(&document.to_string()).unwrap();
        let (runtime, _) = InventionBuilder::new(48_000).build(invention).unwrap();
        let state = runtime.state.lock().unwrap();
        Digest::topology(&state)
    }

    fn document() -> Value {
        let wire = |from: &str, to: &str, port: &str| json!({ "from": from, "from_port": "audio", "to": to, "to_port": port });
        json!({
            "version": "1.0.0",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
                { "id": "amp", "type": "vca" },
                { "id": "dac", "type": "dac" }
            ],
            "connections": [wire("osc", "amp", "audio"), wire("amp", "dac", "audio")]
        })
    }

    #[test]
    fn a_topology_digests_alike_on_every_build_of_the_engine() {
        let sent = serde_json::to_string(&topology(&document())).unwrap();
        assert_eq!(sent, r#""069a13e4d718e1c1""#);
        let read: Digest = serde_json::from_str(&sent).unwrap();
        assert_eq!(read, topology(&document()));
    }

    #[test]
    fn a_digest_ignores_order_and_config() {
        let mut same = document();
        same["modules"].as_array_mut().unwrap().reverse();
        same["connections"].as_array_mut().unwrap().reverse();
        same["modules"][2]["config"]["frequency"] = json!(330.0);
        assert_eq!(topology(&same), topology(&document()));
    }

    #[test]
    fn a_digest_tells_ids_types_and_every_end_of_a_wire_apart() {
        let edits: [fn(&mut Value); 6] = [
            |d| {
                d["modules"][0]["id"] = json!("tone");
                d["connections"][0]["from"] = json!("tone");
            },
            |d| d["modules"][1]["type"] = json!("filter"),
            |d| d["connections"][1]["from"] = json!("osc"),
            |d| d["connections"][0]["to_port"] = json!("level"),
            |d| {
                let twice = d["connections"][0].clone();
                d["connections"].as_array_mut().unwrap().push(twice);
            },
            |d| {
                d["connections"].as_array_mut().unwrap().pop();
            },
        ];
        let mut seen = vec![topology(&document())];
        for (k, edit) in edits.into_iter().enumerate() {
            let mut edited = document();
            edit(&mut edited);
            let digest = topology(&edited);
            assert!(!seen.contains(&digest), "edit {k}");
            seen.push(digest);
        }
    }
}

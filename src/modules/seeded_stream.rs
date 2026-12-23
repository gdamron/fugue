//! A module's random stream and the `seed` control that restarts it.

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};
use serde_json::Value;

use crate::control_request::{ControlDecl, DeclKind, RtValue};
use crate::module_config::{ConfigError, ConfigKey, ConfigReader};

/// What a `seed` control holds, or is written, for no seed.
pub(crate) const UNSEEDED: f32 = -1.0;

/// The highest seed a control shows: an `f32` holds whole numbers exactly
/// to 2^24.
const SEED_LIMIT: f32 = 16_777_216.0;

/// The `seed` control. It clamps only from below: the stream restarts from
/// any number written.
pub(crate) const fn seed_decl(description: &'static str) -> ControlDecl {
    let kind = DeclKind::Number {
        min: UNSEEDED,
        max: SEED_LIMIT,
    };
    ControlDecl::new("seed", kind, RtValue::F32(UNSEEDED), description)
        .clamped(UNSEEDED, f32::MAX)
        .whole()
}

/// The seed `reader`'s config sets at `key`; a saved write of [`UNSEEDED`]
/// is none.
pub(crate) fn configured(
    reader: &ConfigReader,
    key: &ConfigKey,
) -> Result<Option<u64>, ConfigError> {
    let unseeded = reader.get(key.key).and_then(Value::as_f64) == Some(f64::from(UNSEEDED));
    if unseeded {
        return Ok(None);
    }
    reader.int::<u64>(key)
}

/// What the `seed` control of a stream started from `seed` holds.
pub(crate) fn shown(seed: Option<u64>) -> f32 {
    seed.map_or(UNSEEDED, |seed| seed as f32)
}

/// A random stream started from a seed, or from entropy without one.
pub(crate) struct SeededStream {
    pub rng: StdRng,
    /// Where a write of [`UNSEEDED`] restarts the stream from, since the
    /// audio thread cannot ask for entropy: drawn as the stream is built,
    /// then from each stream such a write starts.
    entropy: u64,
}

impl SeededStream {
    /// Starts from `seed`; without one, from entropy or the invention
    /// seed's stream for the module being built.
    pub fn new(seed: Option<u64>) -> Self {
        let mut entropy = StdRng::seed_from_u64(crate::invention::seeding::entropy());
        Self {
            rng: StdRng::seed_from_u64(seed.unwrap_or_else(|| entropy.random())),
            entropy: entropy.random(),
        }
    }

    /// Restarts the stream as a `seed` write of `value` does, handing its
    /// first draws to `begin`, and returns what the control then holds.
    pub fn restart(&mut self, value: f32, begin: impl FnOnce(&mut StdRng)) -> f32 {
        let seed = if value < 0.0 {
            None
        } else {
            Some(value as u64)
        };
        self.rng = StdRng::seed_from_u64(seed.unwrap_or(self.entropy));
        begin(&mut self.rng);
        if seed.is_none() {
            self.entropy = self.rng.random();
        }
        shown(seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draws(stream: &mut SeededStream) -> [u64; 4] {
        std::array::from_fn(|_| stream.rng.random())
    }

    #[test]
    fn a_seed_replays_its_stream_and_no_seed_starts_another() {
        let mut stream = SeededStream::new(Some(7));
        let first = draws(&mut stream);
        assert_eq!(stream.restart(7.0, |_| {}), 7.0);
        assert_eq!(draws(&mut stream), first);

        assert_eq!(stream.restart(UNSEEDED, |_| {}), UNSEEDED);
        let second = draws(&mut stream);
        assert_eq!(stream.restart(UNSEEDED, |_| {}), UNSEEDED);
        let third = draws(&mut stream);
        assert!(first != second && second != third);
    }

    #[test]
    fn a_config_reads_a_saved_no_seed_as_none() {
        const SEED: ConfigKey = ConfigKey::seed("seed");
        let read = |config: Value| configured(&ConfigReader::new("test", &config), &SEED);
        assert_eq!(read(serde_json::json!({})).unwrap(), None);
        assert_eq!(read(serde_json::json!({ "seed": -1 })).unwrap(), None);
        assert_eq!(read(serde_json::json!({ "seed": 9 })).unwrap(), Some(9));
        assert!(read(serde_json::json!({ "seed": -2 })).is_err());
    }
}

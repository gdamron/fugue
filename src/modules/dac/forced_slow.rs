//! A test hook that makes renders slow on purpose, so a test can see what a
//! device short of time does without finding a slow device.

use std::sync::atomic::{AtomicU64, Ordering};

/// The environment variable [`AudioDriver`](super::AudioDriver) reads as it
/// starts a stream: `share:<f>` or `stall:<ms>` (see [`ForcedSlow::parse`]).
/// How a test that runs a whole daemon turns the hook on.
pub const FORCED_SLOW_ENV: &str = "FUGUE_FORCED_SLOW";

/// Test hook: makes renders slow on purpose. Applies whether or not the
/// render is paced: a render no device paces only spins, and what it plays
/// stays bit-identical.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ForcedSlow {
    /// Renders take what they take.
    #[default]
    Off,
    /// Each render takes this share of its audio's duration (0.9 = 90%,
    /// 1.5 = 150%), spun on the clock the render is measured by. The spin
    /// carries what it owes or overshot from one render to the next, so a
    /// coarse clock (whole milliseconds, in a browser) averages out.
    Share(f32),
    /// One render per second of audio takes this many extra milliseconds.
    StallEverySecond {
        /// The extra milliseconds.
        ms: f32,
    },
}

impl ForcedSlow {
    /// Reads `share:<f>` (each render takes `f` of its audio's duration) or
    /// `stall:<ms>` (one render a second takes `ms` more); anything else,
    /// a negative or a non-finite number included, is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, value) = text.trim().split_once(':')?;
        let value: f32 = value.trim().parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        match kind.trim() {
            "share" => Some(Self::Share(value)),
            "stall" => Some(Self::StallEverySecond { ms: value }),
            _ => None,
        }
    }

    /// The hook [`FORCED_SLOW_ENV`] asks for; off when it is unset or not
    /// understood.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_env() -> Self {
        std::env::var(FORCED_SLOW_ENV)
            .ok()
            .and_then(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// One word holding the hook, for an atomic.
    fn pack(self) -> u64 {
        let (kind, value) = match self {
            Self::Off => (0u64, 0.0f32),
            Self::Share(share) => (1, share),
            Self::StallEverySecond { ms } => (2, ms),
        };
        (kind << 32) | u64::from(value.to_bits())
    }

    fn unpack(word: u64) -> Self {
        let value = f32::from_bits(word as u32);
        match word >> 32 {
            1 => Self::Share(value),
            2 => Self::StallEverySecond { ms: value },
            _ => Self::Off,
        }
    }
}

/// A [`ForcedSlow`] a control thread sets and the audio thread reads, in
/// one atomic word.
#[derive(Debug, Default)]
pub(crate) struct ForcedSlowCell(AtomicU64);

impl ForcedSlowCell {
    /// Control thread.
    pub(crate) fn set(&self, slow: ForcedSlow) {
        self.0.store(slow.pack(), Ordering::Relaxed);
    }

    /// Any thread: one relaxed load.
    #[inline]
    pub(crate) fn get(&self) -> ForcedSlow {
        ForcedSlow::unpack(self.0.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_share_and_a_stall_and_nothing_else() {
        assert_eq!(ForcedSlow::parse("share:0.9"), Some(ForcedSlow::Share(0.9)));
        assert_eq!(
            ForcedSlow::parse(" stall: 25 "),
            Some(ForcedSlow::StallEverySecond { ms: 25.0 })
        );
        for text in [
            "",
            "share",
            "share:",
            "share:x",
            "slow:1",
            "share:-1",
            "stall:inf",
        ] {
            assert_eq!(ForcedSlow::parse(text), None, "{text}");
        }
    }

    #[test]
    fn a_cell_holds_each_kind_whole() {
        let cell = ForcedSlowCell::default();
        assert_eq!(cell.get(), ForcedSlow::Off);
        for slow in [
            ForcedSlow::Share(1.5),
            ForcedSlow::StallEverySecond { ms: 5.0 },
            ForcedSlow::Off,
        ] {
            cell.set(slow);
            assert_eq!(cell.get(), slow);
        }
    }
}

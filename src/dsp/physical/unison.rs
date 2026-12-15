//! The strings of one note: one to three stiff strings tuned in unison,
//! struck together by one felt hammer and resting on one bridge.
//!
//! The bridge moves a little. Each string reflects there what arrives,
//! inverted, plus the bridge's own motion: a share (`coupling`) of what
//! all the strings bring it together, and whatever moves it from outside.
//! What the strings do together therefore leaks away through the bridge
//! fast, and what they do against each other (from a slight detune, or a
//! hammer meeting one string harder than another) stays: the note's quick
//! first fall and long second one.
//!
//! The hammer meets all the strings within the same frame: it feels their
//! average motion under it and pushes each by its share. What the note
//! plays is what arrives at the bridge, summed.

use super::felt_hammer::{Felt, FeltHammer};
use super::stiff_string::{StiffString, Stretch, Tuning};
use crate::MAX_BLOCK;

/// The most strings a note has.
pub(crate) const MAX_STRINGS: usize = 3;

/// How the strings of a note spread around its pitch, in detunes: one
/// string sits on it; two sit a detune either side; of three, the middle
/// one sits on it and the outer two a detune either side.
const SPREAD: [[f32; MAX_STRINGS]; MAX_STRINGS] =
    [[0.0, 0.0, 0.0], [-1.0, 1.0, 0.0], [-1.0, 0.0, 1.0]];

/// A reflection slot that no longer exists (its string was laid out
/// anew since).
const GONE: usize = usize::MAX;

/// How many semitones down a note too high for any loop at the rate
/// looks for one that fits, and the ratio of one.
const LOWER_TRIES: usize = 48;
const SEMITONE_DOWN: f32 = 0.943_874_3;

/// What the strings of a note are, read at a strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stringing {
    /// The note's pitch, in radians per sample.
    pub pitch: f32,
    /// The stiffness coefficient `B` at that pitch.
    pub stiffness: f32,
    /// Where the hammer lands, from the nut, as a fraction of the string.
    pub position: f32,
    /// How many strings, 1 to [`MAX_STRINGS`].
    pub count: usize,
    /// How far apart the outer strings are tuned, in cents.
    pub detune: f32,
    /// The fewest frames anything moving the bridge takes to reach the
    /// hammer.
    pub back: usize,
}

/// How the strings lose energy, which can move while they ring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Losses {
    /// What one pass keeps of each string's fundamental.
    pub gain: [f32; MAX_STRINGS],
    /// How much of the top of the band survives a pass, 0 to 1.
    pub bright: f32,
    /// The share of what the strings bring the bridge together that it
    /// sends back to each.
    pub coupling: f32,
}

/// A strike: the hammer, how fast it is thrown, the strings' impedance
/// under it and how the hammer's push is shared between them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Strike {
    pub felt: Felt,
    pub speed: f64,
    /// The impedance of all the strings together, in N·s/m: what the
    /// hammer pushes against, shared evenly between them.
    pub impedance: f64,
    /// How much more one outer string takes of the push than the other,
    /// 0 for an even strike.
    pub imbalance: f32,
}

/// The strings of one note.
pub(crate) struct Unison {
    strings: [StiffString; MAX_STRINGS],
    count: usize,
    /// Each string's pitch, in radians per sample.
    pitches: [f32; MAX_STRINGS],
    /// Each string's share of the hammer's push, in m/s per newton.
    push: [f32; MAX_STRINGS],
    hammer: FeltHammer,
    /// Where frame `i`'s reflections went, for the bridge input to join
    /// them ([`Self::move_bridge`]).
    slots: [[usize; MAX_STRINGS]; MAX_BLOCK],
    /// The largest wave sent since last asked.
    written: f32,
    /// The longest a pass round the loop takes.
    pass: usize,
}

impl Unison {
    /// Silent strings at `sample_rate`, whose loops can be up to `longest`
    /// samples.
    pub(crate) fn new(sample_rate: u32, longest: usize) -> Self {
        Self {
            strings: std::array::from_fn(|_| StiffString::new(longest)),
            count: 1,
            pitches: [0.0; MAX_STRINGS],
            push: [0.0; MAX_STRINGS],
            hammer: FeltHammer::new(sample_rate),
            slots: [[GONE; MAX_STRINGS]; MAX_BLOCK],
            written: 0.0,
            pass: 1,
        }
    }

    /// Silences the strings and lays them out for `stringing`, from frame
    /// `frame` of the run in progress: reflections sent earlier in it no
    /// longer exist.
    pub(crate) fn retune(&mut self, stringing: &Stringing, frame: usize) {
        let count = stringing.count.clamp(1, MAX_STRINGS);
        let spread = SPREAD[count - 1];
        let detune = if stringing.detune.is_finite() {
            stringing.detune
        } else {
            0.0
        };
        let ratio = |s: usize| (spread[s] * detune / 1200.0).exp2();
        let sharpest_ratio = (0..count).map(ratio).fold(1.0, f32::max);
        // A note too high for any loop at this rate plays as the highest
        // semitone below it that fits, its strings keeping their detune, so
        // a strike never finds the layout of whatever note came before.
        let plain = Stretch::default();
        let (position, back) = (stringing.position, stringing.back);
        let mut base = stringing.pitch;
        for _ in 0..LOWER_TRIES {
            if Tuning::of(base * sharpest_ratio, plain, position, back).is_some() {
                break;
            }
            base *= SEMITONE_DOWN;
        }
        let pitch_of = |s: usize| base * ratio(s);
        // The sharpest string has the least room: the chain is designed to
        // fit it, and every string takes the same.
        let room = Tuning::room(base * sharpest_ratio, position, back);
        let stretch = Stretch::design(base, stringing.stiffness, room);
        self.count = count;
        self.pass = 1;
        for (s, string) in self.strings.iter_mut().enumerate() {
            if s >= count {
                string.silence();
                self.pitches[s] = base;
                continue;
            }
            let pitch = pitch_of(s);
            // A loop too short for the chain (a pitch at the very top) goes
            // without it.
            let tuning = Tuning::of(pitch, stretch, position, back)
                .map(|tuning| (tuning, stretch))
                .or_else(|| Tuning::of(pitch, plain, position, back).map(|tuning| (tuning, plain)));
            match tuning {
                Some((tuning, stretch)) => string.retune(&tuning, stretch),
                None => string.silence(),
            }
            self.pitches[s] = pitch;
            self.pass = self.pass.max(string.pass());
        }
        for slots in &mut self.slots[..frame.min(MAX_BLOCK)] {
            *slots = [GONE; MAX_STRINGS];
        }
        self.hammer.stop();
    }

    /// Throws the hammer at the strings as they are.
    pub(crate) fn strike(&mut self, strike: &Strike) {
        let impedance = if strike.impedance.is_finite() {
            strike.impedance.max(1.0e-3)
        } else {
            1.0
        };
        let imbalance = strike.imbalance.clamp(0.0, 0.9);
        let lean = [1.0, -1.0, 0.0];
        let lean = if self.count == 3 {
            [1.0, 0.0, -1.0]
        } else {
            lean
        };
        for (s, (push, lean)) in self.push.iter_mut().zip(lean).enumerate() {
            // Each string's own impedance is the note's over its count, so
            // its share of the push is the note's times the count.
            let share = if s < self.count {
                1.0 + lean * imbalance
            } else {
                0.0
            };
            *push = share / (2.0 * impedance) as f32;
        }
        let felt = Felt {
            give: 1.0 / (2.0 * impedance),
            ..strike.felt
        };
        self.hammer.throw(felt, strike.speed);
    }

    /// Plays frame `frame` of a run: what arrives at the bridge, summed,
    /// and the force the hammer presses with (0 once it has left). The
    /// strings keep `losses` for this pass, scaled by `damper`.
    #[inline]
    pub(crate) fn frame(&mut self, losses: &Losses, damper: f32, frame: usize) -> (f32, f32) {
        let count = self.count;
        let strings = &mut self.strings[..count];
        let mut arrived = [0.0f32; MAX_STRINGS];
        let mut waves = [(0.0f32, 0.0f32); MAX_STRINGS];
        let (mut total, mut free) = (0.0, 0.0);
        for (s, string) in strings.iter_mut().enumerate() {
            arrived[s] = string.arrive(losses.gain[s] * damper, losses.bright);
            total += arrived[s];
            waves[s] = string.at_hammer();
            free += waves[s].0 + waves[s].1;
        }
        let force = self.hammer.contact(free / count as f32);
        let bridge = losses.coupling * total;
        let slots = &mut self.slots[frame.min(MAX_BLOCK - 1)];
        for (s, string) in self.strings[..count].iter_mut().enumerate() {
            let push = force * self.push[s];
            let (from_nut, from_bridge) = waves[s];
            let toward_bridge = from_nut + push;
            let reflected = bridge - arrived[s];
            self.written = (self.written).max(toward_bridge.abs()).max(reflected.abs());
            slots[s] = string.send(toward_bridge, from_bridge + push, reflected);
        }
        (total, force)
    }

    /// Moves the bridge by `x` (m/s) from outside at frame `frame` of the
    /// run: every string's reflection then carries it. Frames run before
    /// the strings were last laid out take nothing.
    #[inline]
    pub(crate) fn move_bridge(&mut self, x: f32, frame: usize) {
        let slots = self.slots[frame.min(MAX_BLOCK - 1)];
        for (string, slot) in self.strings[..self.count].iter_mut().zip(slots) {
            if slot != GONE {
                string.add_reflected(slot, x);
            }
        }
    }

    /// Each string's pitch, in radians per sample.
    pub(crate) fn pitches(&self) -> &[f32] {
        &self.pitches[..self.count]
    }

    pub(crate) fn count(&self) -> usize {
        self.count
    }

    /// Whether the hammer is still near the strings.
    pub(crate) fn hammer_flying(&self) -> bool {
        self.hammer.flying()
    }

    /// The largest wave sent into the strings since last asked.
    pub(crate) fn take_written(&mut self) -> f32 {
        std::mem::take(&mut self.written)
    }

    /// The largest wave the strings hold.
    #[cfg(test)]
    pub(crate) fn loudest(&self) -> f32 {
        (self.strings[..self.count].iter()).fold(0.0f32, |most, s| most.max(s.loudest()))
    }

    /// Silences every string and stops the hammer, keeping the layout.
    pub(crate) fn silence(&mut self) {
        for string in &mut self.strings {
            string.silence();
        }
        self.hammer.stop();
        self.written = 0.0;
    }

    /// Silences the strings at frame `frame` of a run, after it played: the
    /// bridge's motion in it and the frames before, taken in or not yet, is
    /// gone with the rest.
    pub(crate) fn silence_at(&mut self, frame: usize) {
        self.silence();
        for slots in &mut self.slots[..(frame + 1).min(MAX_BLOCK)] {
            *slots = [GONE; MAX_STRINGS];
        }
    }

    /// The most frames a wave takes to go once round a string.
    pub(crate) fn pass(&self) -> usize {
        self.pass
    }
}

#[cfg(test)]
#[path = "unison_tests.rs"]
mod tests;

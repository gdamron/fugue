//! A stiff string cut at the point a hammer strikes it, written from the
//! published physics of struck strings (a digital waveguide whose loop
//! holds a chain of allpasses for stiffness), not ported from another
//! project.
//!
//! One string is a single loop of travelling waves, one period long, cut
//! where the hammer meets it. A wave leaving the hammer toward the bridge
//! runs through the `out` line and the string's filters, arrives at the
//! bridge, is reflected there and runs back through the `back` line. A wave
//! leaving toward the nut runs out and back through the `nut` line and is
//! reflected, inverted, at the nut. Whatever the hammer pushes in goes both
//! ways, so the two paths' difference is the comb of the strike point.
//!
//! Every line is whole samples long, so nothing in the loop reads between
//! samples (a read between samples is a low-pass, which would cost the top
//! notes their sustain). The loop's filters:
//!
//! - up to [`MAX_STRETCH`] equal first-order allpasses, which let high
//!   partials travel faster, as on a stiff string: its partials run sharp
//!   ([`Stretch`]);
//! - a three-tap loss filter, linear in phase, so how fast the upper
//!   partials die never moves the pitch;
//! - one first-order allpass that takes up the fraction of a sample left
//!   over, solved exactly at the fundamental ([`Tuning`]).
//!
//! The bridge reflection is the caller's: it reads what arrives
//! ([`StiffString::arrive`]) and sends back what leaves
//! ([`StiffString::send`]), which is how strings sharing a bridge hear
//! each other.

use std::f32::consts::{PI, TAU};

#[cfg(test)]
#[path = "stiff_string_tests.rs"]
pub(crate) mod tests;

/// The most allpasses a string's stiffness runs through.
pub(crate) const MAX_STRETCH: usize = 8;

/// The highest allpass count, and how many samples of the loop each
/// allpass must leave room for before another is added.
const SAMPLES_PER_STRETCH: f32 = 6.0;

/// The stiffest an allpass in the chain may be.
const STRONGEST_STRETCH: f32 = -0.995;

/// How far up a stiff string's partials the design matches: the highest
/// partial it places exactly, and the most it lets that partial run sharp,
/// in cents (past that, the equal allpasses bend the lower partials too
/// far).
const MATCHED_PARTIAL: usize = 8;
const MATCHED_CENTS: f32 = 250.0;

/// The fraction allpass's delay is kept between these, in samples, where
/// it is gentle.
const FRACTION_LOW: f32 = 0.5;

/// How a string's stiffness bends its partials: `count` equal first-order
/// allpasses of `coefficient` (negative, so the low partials are held back
/// most). No allpass at all for an ideal string.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Stretch {
    pub count: usize,
    pub coefficient: f32,
}

/// The phase lag, in radians, of a first-order allpass `(a + z⁻¹)/(1 + a·z⁻¹)`
/// at `omega` radians per sample.
#[inline]
pub(crate) fn allpass_lag(omega: f32, a: f32) -> f32 {
    let (sin, cos) = omega.sin_cos();
    omega - 2.0 * (a * sin).atan2(1.0 + a * cos)
}

/// Where a stiff string puts partial `k`, as a multiple of its
/// fundamental: `k·√((1 + B·k²)/(1 + B))`, `B` its stiffness coefficient.
pub(crate) fn stiff_partial(k: f32, b: f32) -> f32 {
    k * ((1.0 + b * k * k) / (1.0 + b)).sqrt()
}

impl Stretch {
    /// The phase lag of the whole chain at `omega`.
    pub(crate) fn lag(&self, omega: f32) -> f32 {
        if self.count == 0 {
            return 0.0;
        }
        self.count as f32 * allpass_lag(omega, self.coefficient)
    }

    /// The chain that makes a loop at `pitch` (radians per sample) ring like
    /// a string of stiffness coefficient `b`, its delay at the fundamental
    /// held within `room` samples.
    ///
    /// The count follows the room the loop has; the coefficient is solved
    /// (by halving its range) so that the highest partial matched lands
    /// where a stiff string puts it: the chain's delay falls from the
    /// fundamental to that partial by what the string's does. Equal
    /// allpasses bend the partials between smoothly, every one sharper
    /// than the last. A loop with too little room for the stiffness asked
    /// gets as much as it has. Some sixty arctangents: cheap enough to run
    /// on the audio thread at each strike.
    pub(crate) fn design(pitch: f32, b: f32, room: f32) -> Self {
        let pitch = pitch.clamp(1.0e-5, PI);
        let count = ((room / SAMPLES_PER_STRETCH).floor() as usize).min(MAX_STRETCH);
        if b <= 0.0 || count == 0 || !b.is_finite() {
            return Self::default();
        }
        // The highest partial under the band that sharpens no further than
        // a stiff chain can follow, and under a fifth of the sample rate.
        let top = ((0.4 * PI / pitch) as usize).clamp(2, MATCHED_PARTIAL);
        let mut k = 2;
        for partial in 2..=top {
            let cents = 1200.0 * (stiff_partial(partial as f32, b) / partial as f32).log2();
            if cents <= MATCHED_CENTS {
                k = partial;
            }
        }
        let ratio = stiff_partial(k as f32, b);
        let high = pitch * ratio;
        if high >= PI {
            return Self::default();
        }
        let m = count as f32;
        // The partial sits where the loop's phase reaches k turns; with the
        // fundamental tuned to one turn, that holds when the chain's lag at
        // the partial falls short of `ratio` times its lag at the
        // fundamental by what the string's sharpening needs.
        let want = TAU * (k as f32 - ratio);
        let miss = |a: f32| m * (allpass_lag(high, a) - ratio * allpass_lag(pitch, a)) - want;
        let fits = |a: f32| m * allpass_lag(pitch, a) / pitch <= room;
        let (mut strong, mut weak) = (STRONGEST_STRETCH, 0.0f32);
        if miss(strong) > 0.0 {
            weak = strong;
        } else {
            for _ in 0..32 {
                let middle = 0.5 * (strong + weak);
                if miss(middle) > 0.0 {
                    weak = middle;
                } else {
                    strong = middle;
                }
            }
        }
        // A coefficient nearer 0 holds the fundamental back less.
        let mut coefficient = 0.5 * (strong + weak);
        if !fits(coefficient) {
            let (mut over, mut under) = (coefficient, 0.0f32);
            for _ in 0..24 {
                let middle = 0.5 * (over + under);
                if fits(middle) {
                    under = middle;
                } else {
                    over = middle;
                }
            }
            coefficient = under;
        }
        Self { count, coefficient }
    }
}

/// How a string's loop is laid out for one pitch: the three lines' whole
/// lengths and the fraction allpass that tunes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tuning {
    /// Out to the nut and back from the hammer, in samples.
    pub nut: usize,
    /// From the hammer to the bridge (the filters follow it).
    pub out: usize,
    /// From the bridge back to the hammer: the shortest way anything
    /// arriving at the bridge from outside reaches the hammer.
    pub back: usize,
    /// The fraction allpass's coefficient.
    pub fraction: f32,
}

impl Tuning {
    /// The layout that tunes a loop to `pitch` (radians per sample) through
    /// `stretch`, struck at `position` (a fraction of the string from the
    /// nut, 0 to 0.5), with the return from the bridge at least `back`
    /// samples. The loss filter adds one sample at every frequency.
    ///
    /// `None` when the loop is too short for the stretch and the lines
    /// together.
    pub(crate) fn of(pitch: f32, stretch: Stretch, position: f32, back: usize) -> Option<Self> {
        let pitch = pitch.clamp(1.0e-5, PI);
        // The whole samples of delay that leave the fraction between its
        // gentle bounds, the loss filter's one sample counted.
        let free = (TAU - stretch.lag(pitch)) / pitch - 1.0;
        let whole = (free - FRACTION_LOW).floor();
        if !whole.is_finite() || whole < (back + 2) as f32 {
            return None;
        }
        let whole = whole as usize;
        let period = TAU / pitch;
        let nut = ((position.clamp(0.0, 0.5) * period).round() as usize).clamp(1, whole - back - 1);
        // What is left goes to the bridge side, the return at least `back`.
        let side = whole - nut;
        let back = (side / 2).max(back).min(side - 1);
        let out = side - back;
        let lag = TAU - pitch * (whole as f32 + 1.0) - stretch.lag(pitch);
        Some(Self {
            nut,
            out,
            back,
            fraction: fraction_for(pitch, lag),
        })
    }

    /// The room, in samples, a loop at `pitch` struck at `position` leaves
    /// a stiffness chain, once its lines (the return at least `back`), its
    /// loss filter and its fraction have theirs.
    pub(crate) fn room(pitch: f32, position: f32, back: usize) -> f32 {
        let period = TAU / pitch.clamp(1.0e-5, PI);
        let nut = (position.clamp(0.0, 0.5) * period).round().max(1.0);
        period - nut - back as f32 - 2.0 - (FRACTION_LOW + 1.0)
    }
}

/// The coefficient of the first-order allpass whose phase lag at `omega` is
/// `lag`: `sin((ω − φ)/2) / sin((ω + φ)/2)`.
pub(crate) fn fraction_for(omega: f32, lag: f32) -> f32 {
    let a = (0.5 * (omega - lag)).sin() / (0.5 * (omega + lag)).sin();
    if a.is_finite() {
        a.clamp(-0.999, 0.999)
    } else {
        0.0
    }
}

/// A ring of samples a whole number of frames long: what is read is what
/// was written that many frames before.
pub(crate) struct Line {
    samples: Vec<f32>,
    len: usize,
    at: usize,
}

impl Line {
    /// A line that can be up to `capacity` frames long, 1 frame now.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            samples: vec![0.0; capacity.max(1)],
            len: 1,
            at: 0,
        }
    }

    /// Makes it `len` frames long and silent.
    pub(crate) fn reset(&mut self, len: usize) {
        self.len = len.clamp(1, self.samples.len());
        self.samples[..self.len].fill(0.0);
        self.at = 0;
    }

    /// What was written `len` frames ago.
    #[inline]
    pub(crate) fn oldest(&self) -> f32 {
        self.samples[self.at]
    }

    /// Writes this frame's sample, returning where it went.
    #[inline]
    pub(crate) fn push(&mut self, x: f32) -> usize {
        let slot = self.at;
        self.samples[slot] = x;
        self.at += 1;
        if self.at == self.len {
            self.at = 0;
        }
        slot
    }

    /// Adds `x` to the sample at `slot`, written by an earlier `push` and
    /// not yet read.
    #[inline]
    pub(crate) fn add(&mut self, slot: usize, x: f32) {
        if let Some(sample) = self.samples.get_mut(slot) {
            *sample += x;
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// The largest magnitude it holds.
    #[cfg(test)]
    pub(crate) fn loudest(&self) -> f32 {
        let held = &self.samples[..self.len];
        held.iter().fold(0.0f32, |most, x| most.max(x.abs()))
    }
}

/// The largest any wave in a string may grow, so nothing fed in can run
/// it away to infinity.
const BOUND: f32 = 64.0;

/// One stiff string. Its lines are sized once for the longest loop.
pub(crate) struct StiffString {
    nut: Line,
    out: Line,
    back: Line,
    stretch: Stretch,
    /// Each allpass's one sample of state.
    stretch_state: [f32; MAX_STRETCH],
    fraction: f32,
    fraction_state: f32,
    /// The loss filter's last two inputs.
    loss: [f32; 2],
}

impl StiffString {
    /// A silent string whose loop can be up to `longest` samples.
    pub(crate) fn new(longest: usize) -> Self {
        Self {
            nut: Line::new(longest),
            out: Line::new(longest),
            back: Line::new(longest),
            stretch: Stretch::default(),
            stretch_state: [0.0; MAX_STRETCH],
            fraction: 0.0,
            fraction_state: 0.0,
            loss: [0.0; 2],
        }
    }

    /// Silences it and lays it out for `tuning` through `stretch`.
    pub(crate) fn retune(&mut self, tuning: &Tuning, stretch: Stretch) {
        self.nut.reset(tuning.nut);
        self.out.reset(tuning.out);
        self.back.reset(tuning.back);
        self.stretch = Stretch {
            count: stretch.count.min(MAX_STRETCH),
            coefficient: stretch.coefficient,
        };
        self.stretch_state = [0.0; MAX_STRETCH];
        self.fraction = tuning.fraction;
        self.fraction_state = 0.0;
        self.loss = [0.0; 2];
    }

    /// Silences it, keeping its layout.
    pub(crate) fn silence(&mut self) {
        for line in [&mut self.nut, &mut self.out, &mut self.back] {
            let len = line.len();
            line.reset(len);
        }
        self.stretch_state = [0.0; MAX_STRETCH];
        self.fraction_state = 0.0;
        self.loss = [0.0; 2];
    }

    /// The wave arriving at the bridge this frame, through the string's
    /// filters: `gain` is what one pass keeps of the fundamental, and
    /// `bright` (0 to 1) how much of the top of the band survives a pass
    /// (1 all of it, 0 none at half the sample rate).
    #[inline]
    pub(crate) fn arrive(&mut self, gain: f32, bright: f32) -> f32 {
        let mut x = self.out.oldest();
        for state in &mut self.stretch_state[..self.stretch.count] {
            let y = self.stretch.coefficient * x + *state;
            *state = x - self.stretch.coefficient * y;
            x = y;
        }
        let y = self.fraction * x + self.fraction_state;
        self.fraction_state = x - self.fraction * y;
        // [h1, h0, h1]: unit gain at DC, `bright` at half the sample rate,
        // and one sample of delay at every frequency.
        let h0 = 0.5 * (1.0 + bright);
        let h1 = 0.25 * (1.0 - bright);
        let lossy = h0 * self.loss[0] + h1 * (y + self.loss[1]);
        self.loss[1] = self.loss[0];
        self.loss[0] = y;
        gain * lossy
    }

    /// The waves reaching the hammer this frame: from the nut (inverted
    /// there) and from the bridge.
    #[inline]
    pub(crate) fn at_hammer(&self) -> (f32, f32) {
        (-self.nut.oldest(), self.back.oldest())
    }

    /// Sends this frame's waves on: `toward_bridge` and `toward_nut` leave
    /// the hammer, `reflected` leaves the bridge. Returns where the
    /// reflection went in the return line, for [`Self::add_reflected`].
    #[inline]
    pub(crate) fn send(&mut self, toward_bridge: f32, toward_nut: f32, reflected: f32) -> usize {
        self.out.push(bounded(toward_bridge));
        self.nut.push(bounded(toward_nut));
        self.back.push(bounded(reflected))
    }

    /// Adds `x` to a reflection sent earlier that has not yet reached the
    /// hammer.
    #[inline]
    pub(crate) fn add_reflected(&mut self, slot: usize, x: f32) {
        self.back.add(slot, x);
    }

    /// The largest wave it holds.
    #[cfg(test)]
    pub(crate) fn loudest(&self) -> f32 {
        let filters = (self.stretch_state.iter())
            .chain([&self.fraction_state])
            .chain(&self.loss)
            .fold(0.0f32, |most, x| most.max(x.abs()));
        (self.nut.loudest())
            .max(self.out.loudest())
            .max(self.back.loudest())
            .max(filters)
    }

    /// The frames a wave takes to go once round the loop, at most.
    pub(crate) fn pass(&self) -> usize {
        self.nut.len() + self.out.len() + self.back.len() + 1 + self.stretch.count + 1
    }
}

/// `x`, kept finite and within [`BOUND`].
#[inline]
fn bounded(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(-BOUND, BOUND)
    } else {
        0.0
    }
}

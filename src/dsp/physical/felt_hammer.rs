//! A felt hammer thrown at strings, written from the published physics of
//! piano hammers (a mass on a spring that stiffens as the felt
//! compresses), not ported from another project.
//!
//! The hammer is a mass flying at the strings. Once its felt touches them,
//! the felt pushes back with a force that grows faster than the
//! compression (`K·cᵖ`, `p` above 1 for felt, near 1 for metal). The force
//! slows the hammer and pushes the strings, which give way at a speed set
//! by their impedance and carry the push off as waves; the waves that come
//! back from the ends push the hammer away. The strike's length and
//! brightness come from that exchange: a harder throw compresses the felt
//! further, where it is stiffer, and leaves sooner.
//!
//! The contact is stiff, so it is solved in [`SUBSTEPS`] steps a frame, in
//! double precision (the felt's compression is a fraction of a
//! millimetre). Only while the hammer is near the strings: a few
//! milliseconds a strike.

use crate::dsp::{exp2, log2};

/// Steps a frame the contact is solved in.
pub(crate) const SUBSTEPS: usize = 8;

/// How long the felt stays clear of the strings before the hammer is
/// taken to have left, in seconds: a string coming back within that
/// time meets it again.
const LEAVE_SECONDS: f64 = 1.0 / 300.0;

/// What a hammer is, read at the strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Felt {
    /// Its mass, in kilograms.
    pub mass: f64,
    /// `K`: the felt's force at a compression of one metre, in N/mᵖ.
    pub stiffness: f64,
    /// `p`: how fast the felt stiffens as it compresses.
    pub exponent: f64,
    /// How fast the strings under it give way, in m/s per newton: one over
    /// twice their impedance, shared by every string it hits.
    pub give: f64,
}

/// A hammer and its flight.
pub(crate) struct FeltHammer {
    felt: Felt,
    /// One step of the contact, in seconds.
    step: f64,
    /// The hammer's travel and speed toward the strings, and the strings'
    /// travel under it, since it was thrown.
    hammer: f64,
    speed: f64,
    strings: f64,
    flying: bool,
    /// Frames the felt has been clear of the strings.
    apart: u32,
    leave_after: u32,
}

impl FeltHammer {
    pub(crate) fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(1) as f64;
        Self {
            felt: Felt {
                mass: 3.0e-3,
                stiffness: 1.0e9,
                exponent: 2.5,
                give: 0.25,
            },
            step: 1.0 / (rate * SUBSTEPS as f64),
            hammer: 0.0,
            speed: 0.0,
            strings: 0.0,
            flying: false,
            apart: 0,
            leave_after: (rate * LEAVE_SECONDS).ceil() as u32,
        }
    }

    /// Throws it at the strings at `speed` (m/s): it arrives this frame.
    pub(crate) fn throw(&mut self, felt: Felt, speed: f64) {
        let sane = |x: f64, low: f64| if x.is_finite() { x.max(low) } else { low };
        self.felt = Felt {
            mass: sane(felt.mass, 1.0e-5),
            stiffness: sane(felt.stiffness, 1.0),
            exponent: sane(felt.exponent, 1.0).min(5.0),
            give: sane(felt.give, 0.0),
        };
        self.hammer = 0.0;
        self.strings = 0.0;
        self.speed = sane(speed, 0.0);
        self.flying = self.speed > 0.0;
        self.apart = 0;
    }

    /// Whether it is still near the strings.
    pub(crate) fn flying(&self) -> bool {
        self.flying
    }

    /// Lets it fall away at once.
    pub(crate) fn stop(&mut self) {
        self.flying = false;
        self.speed = 0.0;
    }

    /// One frame of contact with strings moving at `free` (m/s, their
    /// speed under the hammer before it pushes): the force it presses
    /// them with, averaged over the frame, in newtons. Never negative.
    #[inline]
    pub(crate) fn contact(&mut self, free: f32) -> f32 {
        if !self.flying {
            return 0.0;
        }
        let free = if free.is_finite() { free as f64 } else { 0.0 };
        let Felt {
            mass,
            stiffness,
            exponent,
            give,
        } = self.felt;
        let mut total = 0.0;
        let mut squeezed = 0.0;
        for _ in 0..SUBSTEPS {
            squeezed = self.hammer - self.strings;
            let force = if squeezed > 0.0 {
                stiffness * power(squeezed, exponent)
            } else {
                0.0
            };
            self.strings += (free + force * give) * self.step;
            self.speed -= force / mass * self.step;
            self.hammer += self.speed * self.step;
            total += force;
        }
        if squeezed > 0.0 {
            self.apart = 0;
        } else {
            self.apart += 1;
            if self.apart > self.leave_after {
                self.flying = false;
            }
        }
        let force = (total / SUBSTEPS as f64) as f32;
        if force.is_finite() {
            force.max(0.0)
        } else {
            self.stop();
            0.0
        }
    }
}

/// `x` to the power `p`, for a positive `x`, by fast logarithms: the felt
/// asks it eight times a frame while it touches.
#[inline]
fn power(x: f64, p: f64) -> f64 {
    let x = x as f32;
    if x < 1.0e-30 {
        return 0.0;
    }
    exp2(p as f32 * log2(x)) as f64
}

#[cfg(test)]
#[path = "felt_hammer_tests.rs"]
mod tests;

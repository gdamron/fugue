//! Glides: the ramps a piece's directions start (see
//! `crate::invention::directions`), one per setting, all from the sample the
//! direction fires on and all arriving on one.
//!
//! A glide writes as the request ramp of a user's write does, and ends as
//! one does: with any write that takes its control since. It takes its room
//! with the tables' ramps, which a control thread sizes for every glide the
//! piece's directions can run at once (see `super::super::watch::RampRoom`).

use super::{BeatRamp, RampOn, Ramps, Running};
use crate::control_request::hold::Standing;
use crate::control_request::request::ControlTarget;
use crate::control_request::watch::BeatHost;

/// A setting gliding, and how its values are written.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glide {
    /// In the installed generation's order.
    pub(crate) target: ControlTarget,
    /// Its direction's, at the sample it fired on.
    pub(crate) standing: Standing,
    /// Whether its control holds integers.
    pub(crate) integer: bool,
    /// One of the piece's own controls, moving without its settings: each
    /// glides beside it, so a write to one stops that one alone.
    pub(crate) alone: bool,
}

impl Glide {
    /// Whether a write to `target` writes what it does.
    pub(super) fn reaches(&self, target: &ControlTarget, host: &impl BeatHost) -> bool {
        match self.alone {
            true => self.target == *target,
            false => host.overlaps(&self.target, target),
        }
    }
}

impl Ramps {
    /// Runs `ramp` for `glide`, timed on `clock`, once every ramp on a
    /// control it reaches has ended. Returns false, starting none, when
    /// there is no room. Allocation-, free- and lock-free.
    pub(crate) fn start_glide(&mut self, glide: Glide, clock: usize, ramp: BeatRamp) -> bool {
        self.seat(Running::new(RampOn::Glide(glide), clock, ramp))
    }

    /// The target of every request's ramp, and glide.
    pub(crate) fn targets_mut(&mut self) -> impl Iterator<Item = &mut ControlTarget> {
        let targets = self.entries.iter_mut();
        targets.filter_map(|running| match &mut running.on {
            RampOn::Request { target, .. } | RampOn::Glide(Glide { target, .. }) => Some(target),
            RampOn::Entry { .. } => None,
        })
    }

    /// Where the ramp running on `target`'s own control, a request's or a
    /// glide, will leave it. Allocation-, free- and lock-free.
    pub(crate) fn heading(&self, target: &ControlTarget, host: &impl BeatHost) -> Option<f32> {
        let mut running = (self.entries.iter()).filter(|running| !running.ended);
        running.find_map(|running| {
            let kept = match &running.on {
                RampOn::Request {
                    target: on,
                    standing,
                } => on == target && host.kept(on, *standing),
                RampOn::Glide(glide) => glide.target == *target && host.glides(glide),
                RampOn::Entry { .. } => false,
            };
            kept.then(|| running.ramp.to())
        })
    }
}

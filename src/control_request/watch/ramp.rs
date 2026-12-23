//! Where a ramp in beats starts: at its beat, a watch hands its request
//! to the ramps (see `super::super::ramps`).

use super::{BeatHost, Watches};
use crate::control_request::hold::Standing;
use crate::control_request::outcome::{Outcome, Outcomes, Refusal};
use crate::control_request::ramps::BeatRamp;
use crate::control_request::request::{RequestValue, RtValue, When};

impl Watches {
    /// The watches carrying a ramp: each has room taken in the ramps.
    pub(crate) fn ramps_waiting(&self) -> usize {
        let ramps = |watch: &&super::Watch| match watch.request.when {
            When::Beat(beat) => beat.ramp.is_some(),
            _ => false,
        };
        self.entries.iter().filter(ramps).count()
    }

    /// Starts the ramp watch `i` carries: its beat `beat` (in its clock's
    /// positions now) was reached at sample `due`, and it applies at `now`.
    /// Writing the control's own value, it takes the control as a request
    /// would, and reports so; the ramp then runs from that value among
    /// the ramps. One whose control holds no finite number is refused
    /// ([`Refusal::Unsupported`]). Either way the watch ends.
    /// Allocation- and free-free.
    pub(super) fn start_ramp(
        &mut self,
        i: usize,
        (beat, due, now): (f64, u64, u64),
        host: &mut impl BeatHost,
        outcomes: &mut Outcomes,
    ) {
        let watch = self.entries.remove(i);
        let (When::Beat(time), &RequestValue::Value(RtValue::F32(to))) =
            (watch.request.when, &watch.request.value)
        else {
            unreachable!("Watches::check lets only a number ramp through");
        };
        let Some(beats) = time.ramp else {
            unreachable!("only a ramp starts one");
        };
        let target = watch.request.target;
        let from = host.current(&target).filter(|from| from.is_finite());
        let started = from.zip(Standing::of(&watch.request, due));
        let applying = super::on_beat(watch.request.id, due, now);
        let outcome = match started {
            Some((from, standing)) => outcomes.apply(applying, |outcomes| {
                let value = RequestValue::Value(RtValue::F32(from));
                host.apply(&target, Some(standing), value, outcomes)
            }),
            None => Outcome::Refused(Refusal::Unsupported),
        };
        let latched = super::latched(applying, outcome);
        outcomes.record_on_beat(applying.id, false, outcome, latched, true);
        let Some((from, standing)) = started.filter(|_| outcome.applied_at().is_some()) else {
            return;
        };
        let begun = host
            .timeline(watch.clock)
            .map_or(0, |timeline| timeline.beats_before());
        let ramp = BeatRamp::new(from, to, beat, f64::from(beats), begun);
        self.ramps
            .start((target, watch.clock), standing, ramp, &*host);
    }
}

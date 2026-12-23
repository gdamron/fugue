//! Applying what is due as a segment starts.

use super::RequestDrain;
use crate::invention::graph::publication::Publication;
use crate::invention::graph::SignalGraph;

impl SignalGraph {
    /// Plays what is due at this sample on the graph an offline install of
    /// `publication` replaces, as the drain does before a live install: the
    /// tables the edit removes, rebuilds or takes off their clock play now,
    /// and those it keeps wait for the install (see `BeatHost::defers`).
    /// As an immediate edit installs, the handovers made with the requests
    /// go with them (see `Handover::with_requests`); as a timed edit lands
    /// (`landing`), every handover waits for the install. Offline only.
    pub(in crate::invention::graph) fn play_before_offline_install(
        &mut self,
        mut publication: Box<Publication>,
        landing: bool,
    ) -> Box<Publication> {
        let Some(mut drain) = self.requests.take() else {
            return publication;
        };
        let handovers = match landing {
            true => std::mem::take(&mut publication.handovers),
            false => Vec::new(),
        };
        self.installing = Some(publication);
        let _ = self.apply_due(&mut drain, self.current_sample);
        self.requests = Some(drain);
        let mut publication = self.installing.take().expect("installing until now");
        if landing {
            publication.handovers = handovers;
        }
        publication
    }

    /// Applies every request in `drain` due at `now`, those timed in beats
    /// included, and returns how many samples until the next may be due.
    /// The publication of an edit `installing` once they have applied
    /// hands its survivors what it carries for them with the requests (see
    /// `Handover::with_requests`), after those due and before the beats.
    /// Allocation-, free- and lock-free.
    pub(super) fn apply_due(&mut self, drain: &mut RequestDrain, now: u64) -> Option<u64> {
        // New beat spans count from the clocks as they are before a
        // request timed in samples (a reset) moves them. An edit splits
        // the sample: what was submitted before it applies before it
        // installs, so a span submitted after the edit counts from after
        // such a reset.
        drain.watches.arm(drain.installed, self);
        // Conditions start reading here and read controls; one met in a
        // segment its target had already computed applies now, late.
        let outcomes = &mut drain.pending.outcomes;
        drain
            .conditions
            .start(now, drain.installed, &*self, outcomes);
        self.apply_conditions(drain, None, now);
        let ramps = &mut drain.watches.ramps;
        // At a ramp's own rank and sample, a write leaves the hold as the
        // ramp took it: it ends the ramp itself.
        while (drain.pending).apply_due(now, drain.installed, |target, standing, value, report| {
            self.stage_over_ramps(target, standing, value, report, ramps)
        }) {
            self.finish_events();
        }
        // One may wait on a write staged before it started (in the pass
        // before an edit installed): once the writes due with it are
        // weighed against it, it applies before the condition is checked,
        // as a watched write applies at once with no edit between them.
        self.flush_watched(&mut drain.pending.outcomes);
        if let Some(publication) = self.installing.take() {
            let hand_over = |graph: &mut Self, publication: &mut Box<Publication>| {
                graph.hand_over_with_requests(publication)
            };
            let restore = |graph: &mut Self, publication| graph.installing = Some(publication);
            self.restoring(publication, hand_over, restore);
        }
        // What those requests applying met applies with them, before beats
        // are placed: it may move a clock (a tempo). So may what the beats
        // applying meet, so beats are placed again until none applies.
        let beats = loop {
            let chains = &drain.pending.outcomes.chains;
            drain.conditions.chain(drain.installed, chains);
            self.apply_conditions(drain, None, now);
            let outcomes = &mut drain.pending.outcomes;
            let beats = self.watch_beats(&mut drain.watches, outcomes, drain.installed);
            let waiting = drain.conditions.len();
            if waiting == 0 {
                break beats;
            }
            let chains = &drain.pending.outcomes.chains;
            drain.conditions.chain(drain.installed, chains);
            self.apply_conditions(drain, None, now);
            if drain.conditions.len() == waiting {
                break beats;
            }
        };
        // One met with an offset to run splits the block where it is due: a
        // target not split as it computes (a feedback group's member, a
        // sink) applies what is due only as a segment starts.
        let met = drain.conditions.next_due(drain.installed, now);
        let next = match (drain.pending.next_due(drain.installed), met) {
            (Some(at), Some(due)) => Some(at.min(due)),
            (at, due) => at.or(due),
        };
        let next = next.map(|at| at - now);
        match beats {
            Some(wait) => Some(next.map_or(wait, |next| next.min(wait))),
            None => next,
        }
    }

    /// Applies every request due at the current sample, those timed in
    /// beats included, and returns the length of the segment to process
    /// next: up to the next due request, at most `remaining` frames, at
    /// least one. Allocation-, free- and lock-free.
    pub(in crate::invention::graph) fn apply_due_requests(&mut self, remaining: usize) -> usize {
        let now = self.current_sample;
        let apply_due = |graph: &mut Self, drain: &mut RequestDrain| graph.apply_due(drain, now);
        let Some(mut next) = self.with_drain(apply_due) else {
            return remaining;
        };
        if let Some(drain) = &mut self.requests {
            drain.pending.outcomes.weighed();
        }
        // A timed edit due now installs once what is due with it has
        // applied; what it maps may then be due too, and the tables it
        // keeps play on it (see `BeatHost::defers`).
        if self.land_timed_edit() {
            if let Some(due) = self.with_drain(apply_due) {
                next = due;
            }
        }
        next.map_or(remaining, |next| next.min(remaining as u64) as usize)
    }
}

//! Requests timed in beats on the audio thread: each waits on its clock
//! and applies at the sample its clock's position reaches the beat (see
//! [`crate::control_request::Watches`]). The modules' tables play there
//! too (see [`crate::control_request::BeatTable`]), each on the clock
//! output connected to its clock input.

use super::{Publication, RoutingConnection, SignalGraph};
use crate::control_request::{
    flush_staged, kept_hold, table_ramps, take_automation, BeatHost, BeatTable, ControlCells,
    ControlIndex, ControlTarget, Glide, Outcome, Outcomes, Player, RampRoom, Ramps, RequestValue,
    RtValue, Standing, StepClock, Timeline, Watches,
};

impl BeatHost for SignalGraph {
    fn timeline(&self, module_idx: usize) -> Option<&dyn Timeline> {
        let (_, instance) = self.modules.get_index(module_idx)?;
        instance.module().timeline()
    }

    fn latch(&mut self, module_idx: usize) {
        if let Some((_, instance)) = self.modules.get_index_mut(module_idx) {
            if let Some(timeline) = instance.module_mut().timeline_mut() {
                timeline.latch();
            }
        }
    }

    fn current(&mut self, target: &ControlTarget) -> Option<f32> {
        let (_, instance) = self.modules.get_index_mut(target.module_idx)?;
        // Automation still waiting was written before this sample.
        take_automation(instance.module_mut());
        let module = instance.module();
        // A development's control reads its first alias, to the leaf, as a
        // scheduler's ramp does (`Automation::current`).
        // A write staged on it is where it will be.
        let value = match module.alias_value(target.control) {
            Some(value) => value,
            None => module.declared()?.1.current(target.control)?,
        };
        match value {
            RtValue::F32(value) => Some(value),
            _ => None,
        }
    }

    fn kept(&self, target: &ControlTarget, standing: Standing) -> bool {
        self.modules
            .get_index(target.module_idx)
            .is_some_and(|(_, instance)| kept_hold(instance.module(), target.control, standing))
    }

    fn overlaps(&self, a: &ControlTarget, b: &ControlTarget) -> bool {
        // Two modules' controls are apart (a development's inner graph is
        // its own), but for a piece's own, whose settings are on others.
        if a.module_idx != b.module_idx {
            let own = self.moves_settings(a.module_idx) || self.moves_settings(b.module_idx);
            return own && self.reach_alike(a, b);
        }
        if a.control == b.control {
            return true;
        }
        let Some((_, instance)) = self.modules.get_index(a.module_idx) else {
            return false;
        };
        let module = instance.module();
        let mut shared = false;
        module.for_each_alias(a.control, &mut |_, cells, index| {
            module.for_each_alias(b.control, &mut |_, other, other_index| {
                shared |= std::ptr::eq(cells, other) && index == other_index;
            });
        });
        shared
    }

    fn glides(&self, glide: &Glide) -> bool {
        self.holds_glide(glide)
    }

    fn glide(&mut self, glide: &Glide, value: f32, outcomes: &mut Outcomes) -> bool {
        self.put_glide(glide, value, outcomes)
    }

    fn written(&mut self, target: &ControlTarget, ramps: &mut Ramps) {
        self.settle_written(target, ramps);
    }

    fn finish_events(&mut self) {
        SignalGraph::finish_events(self);
    }

    fn table(&self, module_idx: usize) -> Option<&dyn BeatTable> {
        let (_, instance) = self.modules.get_index(module_idx)?;
        instance.module().beat_table()
    }

    /// An immediate edit's publication, or a timed edit's taken this
    /// sample, keeping the module's table on the drain (see
    /// [`Self::keeps_table`]).
    fn defers(&self, module_idx: usize) -> bool {
        let landing = match &self.link {
            Some(link) => link.landing(),
            None => self.offline_landing(),
        };
        self.installing
            .as_deref()
            .or(landing)
            .is_some_and(|publication| self.keeps_table(publication, module_idx))
    }

    fn apply(
        &mut self,
        target: &ControlTarget,
        standing: Option<Standing>,
        value: RequestValue,
        outcomes: &mut Outcomes,
    ) -> Result<(), Outcome> {
        self.apply_now(target, standing, value, outcomes)
    }
}

impl SignalGraph {
    /// Whether some control is written by a write to `a` and by one to `b`,
    /// two modules' controls: either itself, or one it reaches.
    fn reach_alike(&self, a: &ControlTarget, b: &ControlTarget) -> bool {
        let reach = |target: &ControlTarget, f: &mut dyn FnMut(&ControlCells, ControlIndex)| {
            let Some((_, instance)) = self.modules.get_index(target.module_idx) else {
                return;
            };
            let module = instance.module();
            if let Some((_, cells)) = module.declared() {
                f(cells, target.control);
            }
            module.for_each_alias(target.control, &mut |_, cells, index| f(cells, index));
        };
        let mut shared = false;
        reach(a, &mut |cells, index| {
            reach(b, &mut |other, other_index| {
                shared |= std::ptr::eq(cells, other) && index == other_index;
            });
        });
        shared
    }

    /// Gives the drain room for every ramp its modules' tables can run at
    /// once, and every glide its piece's directions can (see [`RampRoom`]),
    /// when it holds less, and returns the room
    /// it holds. Allocates and frees: a control thread, before the graph
    /// goes live or under an offline render's lock.
    pub(crate) fn fit_table_ramps(&mut self) -> usize {
        let tables = self
            .modules
            .values()
            .filter_map(|instance| instance.module().beat_table());
        let glides = self.own_controls().map(|own| own.declared().most_glides());
        let needed = tables.map(table_ramps).sum::<usize>() + glides.unwrap_or(0);
        let Some(drain) = self.requests.as_mut() else {
            return 0;
        };
        if RampRoom::fitting(needed) > drain.watches.table_room() {
            drain.watches.take_room(&mut RampRoom::new(needed));
        }
        drain.watches.table_room()
    }

    /// Whether `publication` keeps the table of the module at `module_idx`
    /// on the drain as it is: the module surviving, stepping on the clock
    /// output it steps on now (the only source on its table's clock
    /// input), the clock surviving. The drain then plays it after the
    /// install, with every other table it keeps, in module order. One it
    /// removes, rebuilds or takes off its clock plays before the install,
    /// on the graph it leaves. Allocation-free.
    fn keeps_table(&self, publication: &Publication, module_idx: usize) -> bool {
        let Some((id, instance)) = self.modules.get_index(module_idx) else {
            return false;
        };
        if publication.remap.get(module_idx).is_none() {
            return false;
        }
        let Some(table) = instance.module().beat_table() else {
            return false;
        };
        let input = table.clock_input();
        let now = only_source(&self.edges, id, input);
        let next = only_source(&publication.edges, id, input);
        let (Some(now), Some(next)) = (now, next) else {
            return false;
        };
        let survives = self
            .modules
            .get_index_of(&now.from_module)
            .is_some_and(|clock| publication.remap.get(clock).is_some());
        survives && now.from_module == next.from_module && now.from_port == next.from_port
    }

    /// Applies every watch due at the current sample, after the requests
    /// due then, then writes every ramp running its value there, and
    /// returns how many samples until the next watch may be due or ramp
    /// arrive: the segment then ends just before it. Allocation-, free-
    /// and lock-free.
    pub(super) fn watch_beats(
        &mut self,
        watches: &mut Watches,
        outcomes: &mut Outcomes,
        installed: u64,
    ) -> Option<u64> {
        if std::mem::take(&mut self.tables_stale) {
            self.find_tables(watches);
        }
        if watches.is_empty() {
            return None;
        }
        // A clock's position counts its automation from here, as its
        // requests do (written before this sample, taken before it plays).
        // So a request timed in beats applies after automation written for
        // the same sample, and wins; one timed in samples applies before
        // it, and the automation wins.
        self.take_clocks(watches, outcomes, installed);
        // An application can move a clock (a reset or tempo timed on
        // beats), and so can a ramp's write (one of a tempo), so pass again
        // after them until none applies, the deadlines then as the clocks
        // run after every write: each watch applies at most once a sample,
        // and a ramp writes the same value again at the same sample, so
        // this ends.
        //
        // A table's entry, or its ramp, writes automation, which every
        // clock waited on then takes, so the deadlines see a tempo written.
        let now = self.current_sample;
        loop {
            if watches.pass(now, installed, self, outcomes).0 {
                self.take_clocks(watches, outcomes, installed);
                continue;
            }
            watches.ramps.step(installed, self, outcomes);
            self.take_clocks(watches, outcomes, installed);
            let arrives = watches.ramps.arrival(installed, self);
            let (applied, wait) = watches.pass(now, installed, self, outcomes);
            self.take_clocks(watches, outcomes, installed);
            if !applied {
                return match (wait, arrives) {
                    (Some(wait), Some(arrives)) => Some(wait.min(arrives)),
                    (wait, arrives) => wait.or(arrives),
                };
            }
        }
    }

    /// Takes what was written to every clock a watch, ramp or table waits
    /// on, staged and automation, so its timeline settles it before beats
    /// are placed on it. Other modules' writes stay staged.
    fn take_clocks(&mut self, watches: &Watches, outcomes: &mut Outcomes, installed: u64) {
        for clock in watches.clocks(installed) {
            if let Some((_, instance)) = self.modules.get_index_mut(clock) {
                flush_staged(instance.module_mut(), outcomes);
                take_automation(instance.module_mut());
            }
        }
    }

    /// Finds every module's table and the clock it steps on, after the
    /// modules or their routes changed, telling each table who plays it:
    /// the drain on one clock output on its clock input, the drain on the
    /// edges of any other signal or mix of them (one computing outside a
    /// feedback group), or, with nothing on its clock input, in a feedback
    /// group or with no room, its module. The tables played before are
    /// found first, so the room of those gone is free for new ones; then the
    /// cursors are put in module order. Allocation-, free- and lock-free.
    fn find_tables(&self, watches: &mut Watches) {
        let Watches {
            cursors,
            ramps,
            edges,
            ..
        } = watches;
        cursors.seek();
        edges.seek();
        for known in [true, false] {
            for (module, (id, instance)) in self.modules.iter().enumerate() {
                let Some(table) = instance.module().beat_table() else {
                    continue;
                };
                if (cursors.has(table.id()) || edges.has(table.id())) != known {
                    continue;
                }
                let input = table.clock_input();
                let clock = only_source(&self.edges, id, input)
                    .and_then(|edge| self.step_clock(&edge.from_module, &edge.from_port));
                let player = if cursors.found(table.id(), module, clock, ramps) {
                    Player::Clock
                } else if clock.is_none()
                    && self
                        .edge_ports(module, table)
                        .is_some_and(|ports| edges.found(table, module, ports))
                {
                    Player::Edges
                } else {
                    Player::Module
                };
                table.set_played(player);
            }
            if known {
                cursors.prune(ramps);
                edges.prune();
            }
        }
        cursors.sought(ramps);
        edges.sought(self);
    }

    /// The clock whose output `port` of module `id` is, if it is one, told
    /// apart by its instance's token: the same wherever it moves, another
    /// for a clock replacing it.
    fn step_clock(&self, id: &str, port: &str) -> Option<StepClock> {
        let (module, _, instance) = self.modules.get_full(id)?;
        let (id, beats) = instance.module().gate_beats(port)?;
        Some(StepClock { module, id, beats })
    }
}

/// The only route in `edges` into `module`'s `port`, if exactly one.
pub(super) fn only_source<'a>(
    edges: &'a [RoutingConnection],
    module: &str,
    port: &str,
) -> Option<&'a RoutingConnection> {
    let mut sources = edges
        .iter()
        .filter(|edge| edge.to_module == module && edge.to_port == port);
    match (sources.next(), sources.next()) {
        (Some(edge), None) => Some(edge),
        _ => None,
    }
}

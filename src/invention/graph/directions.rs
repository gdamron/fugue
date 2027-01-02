//! Carrying out a piece's directions (see [`crate::invention::directions`]):
//! the one just fired changes every setting its changes name, at the sample
//! its write applies.
//!
//! Each change is a user's write made at that sample: it loses to a
//! higher-ranked one there, holds its setting against automation from then
//! on, and ends whatever ramp ran on it. What does not glide changes at
//! once. Each number then starts its [`Glide`] from where it stands, all on
//! the piece's clock, so they arrive together; with no clock, or no room,
//! it goes straight there.
//!
//! A `by` counts from where its setting is heading, not from where a glide
//! has brought it, so firing twice ends where firing once and then again
//! does.

use super::SignalGraph;
use crate::control_request::{
    admits_hold, apply_declared, flush_staged, take_automation, take_hold, BeatHost, BeatRamp,
    ControlIndex, ControlTarget, Glide, Outcomes, Ramps, RtValue, Standing,
};
use crate::invention::directions::changes::{Goal, Number};
use crate::invention::piece_controls::{Change, PieceControls};
use crate::invention::shown_controls::moves::PIECE;

/// The beats a direction glides over, and where on which clock they start.
#[derive(Clone, Copy)]
struct Over {
    clock: usize,
    start: f64,
    /// The beats the clock had begun before its latest reset.
    beats_before: u64,
    beats: f64,
}

impl SignalGraph {
    /// Settles a write just applied to `target` with `ramps`: it ends those
    /// on what it reaches, and a direction it fired makes its changes.
    /// Allocation-, free- and lock-free.
    pub(super) fn settle_written(&mut self, target: &ControlTarget, ramps: &mut Ramps) {
        ramps.supersede(target, &*self);
        if self.fired(target) {
            self.fire(target, Some(ramps));
        }
    }

    /// [`Self::settle_written`] for a write made with no request, to
    /// `control` of the module at `module_idx`, with the drain's ramps.
    pub(super) fn settle_direct(&mut self, module_idx: usize, control: ControlIndex) {
        let target = |generation| ControlTarget {
            generation,
            module_idx,
            control,
        };
        let settled = self.with_drain(|graph, drain| {
            let target = target(drain.installed);
            graph.settle_written(&target, &mut drain.watches.ramps);
        });
        if settled.is_none() && self.fired(&target(0)) {
            self.fire(&target(0), None);
        }
    }

    /// The module at `module_idx`, when it has the piece's own controls.
    fn piece_at(&self, module_idx: usize) -> Option<&PieceControls> {
        let (_, instance) = self.modules.get_index(module_idx)?;
        instance.module().piece_controls()
    }

    /// Whether the write just applied to `target` fired a direction.
    fn fired(&self, target: &ControlTarget) -> bool {
        (self.piece_at(target.module_idx)).is_some_and(|own| own.take_fired(target.control))
    }

    /// Makes each change of the direction `fired`: those that do not glide,
    /// then those that do, as the clock then runs.
    fn fire(&mut self, fired: &ControlTarget, mut ramps: Option<&mut Ramps>) {
        let glides = |own: &PieceControls| own.glides_over(fired.control);
        let beats = self.piece_at(fired.module_idx).and_then(glides);
        let change = |graph: &Self, position| {
            let own = graph.piece_at(fired.module_idx)?;
            own.change(fired.control, position)
        };
        for gliding in [false, true] {
            let over = beats.filter(|_| gliding);
            let over = over.and_then(|beats| self.over(fired.module_idx, beats));
            let mut position = 0;
            while let Some(change) = change(self, position) {
                position += 1;
                let target = change.target(fired);
                let glides = beats.is_some() && self.number(&target).is_some();
                if glides == gliding {
                    self.make(&change, &target, over, ramps.as_deref_mut());
                }
            }
        }
    }

    /// The `beats` from this sample on, on the clock the piece at `own`
    /// names, or else the graph's first.
    fn over(&self, own: usize, beats: f64) -> Option<Over> {
        let named = self.piece_at(own)?.main_clock();
        let clock = named.filter(|clock| self.timeline(*clock).is_some());
        let clock = clock.or_else(|| {
            (0..self.modules.len()).find(|module_idx| self.timeline(*module_idx).is_some())
        })?;
        let timeline = self.timeline(clock)?;
        Some(Over {
            clock,
            start: timeline.position().max(0.0),
            beats_before: timeline.beats_before(),
            beats,
        })
    }

    /// What `target` holds, when that is a number (never an event).
    fn number(&self, target: &ControlTarget) -> Option<Number> {
        let (_, instance) = self.modules.get_index(target.module_idx)?;
        let (table, cells) = instance.module().declared()?;
        let (decl, _) = table.decl(target.control)?;
        Number::of(decl, cells.narrowed(target.control)).filter(|_| !decl.event)
    }

    /// Makes `change` to `target`: over the beats `over` gives, or at once.
    fn make(
        &mut self,
        change: &Change,
        target: &ControlTarget,
        over: Option<Over>,
        mut ramps: Option<&mut Ramps>,
    ) {
        let standing = Standing::user(self.current_sample);
        let Some((_, instance)) = self.modules.get_index_mut(target.module_idx) else {
            return;
        };
        let declared = instance.module().declared();
        let event = declared
            .and_then(|(table, _)| table.decl(target.control))
            .is_some_and(|(decl, _)| decl.event);
        if !event && admits_hold(instance.module(), target.control, standing).is_err() {
            return;
        }
        // Automation still waiting was written before this sample.
        take_automation(instance.module_mut());
        let heading = (ramps.as_deref()).and_then(|ramps| ramps.heading(target, &*self));
        let Some(to) = self.arrives(change, target, heading) else {
            return;
        };
        if let Some(ramps) = ramps.as_deref_mut() {
            ramps.supersede(target, &*self);
        }
        let glides = match (over, ramps, to) {
            (Some(over), Some(ramps), RtValue::F32(_) | RtValue::I32(_)) => {
                self.glide_to(target, to, (standing, over), ramps)
            }
            _ => false,
        };
        if !glides {
            self.put(target.module_idx, target.control, to);
            let _ = self.move_settings(target.module_idx, target.control);
        }
        if let (false, Some((_, instance))) = (event, self.modules.get_index(target.module_idx)) {
            take_hold(instance.module(), target.control, standing);
        }
    }

    /// Where the ramp in beats running on control `key` of module `id`, a
    /// direction's glide or a request's, will leave it, within the range the
    /// piece now holds it to; `None` when none runs there. Neither a
    /// schedule's ramp nor one on another key of a development's that
    /// reaches the same setting is read.
    pub(crate) fn heading(&self, id: &str, key: &str) -> Option<f32> {
        let (module_idx, _, instance) = self.modules.get_full(id)?;
        let drain = self.requests.as_ref()?;
        let target = ControlTarget {
            generation: drain.installed,
            module_idx,
            control: instance.module().declared()?.0.resolve(key)?,
        };
        let to = drain.watches.ramps.heading(&target, self)?;
        Some((self.number(&target)).map_or(to, |number| number.nearest(to)))
    }

    /// Where `change` takes `target`, whose ramp, if one runs, is `heading`
    /// for a value.
    fn arrives(
        &mut self,
        change: &Change,
        target: &ControlTarget,
        heading: Option<f32>,
    ) -> Option<RtValue> {
        let picked = match change.goal {
            Goal::To(value) => return Some(value),
            Goal::By(by) => heading.or_else(|| self.stands(target))? + by,
            Goal::Between(min, max) => {
                let drawn = self.draw();
                min + (max - min) * drawn
            }
        };
        let held = self.number(target)?.nearest(picked);
        Some(match self.integer(target) {
            true => RtValue::I32(held as i32),
            false => RtValue::F32(held),
        })
    }

    /// The next random number of the piece's.
    fn draw(&mut self) -> f32 {
        let own = self.modules.get_mut(PIECE);
        let own = own.and_then(|instance| instance.module_mut().piece_controls_mut());
        own.map_or(0.0, PieceControls::draw)
    }

    /// Whether `target` holds integers.
    fn integer(&self, target: &ControlTarget) -> bool {
        matches!(self.holds(target), Some(RtValue::I32(_)))
    }

    /// The value `target` holds: a development's, where its first inner
    /// control stands.
    fn holds(&self, target: &ControlTarget) -> Option<RtValue> {
        let (_, instance) = self.modules.get_index(target.module_idx)?;
        let module = instance.module();
        let reached = module.alias_value(target.control);
        reached.or_else(|| module.declared()?.1.current(target.control))
    }

    /// The number `target` stands at.
    fn stands(&self, target: &ControlTarget) -> Option<f32> {
        match self.holds(target)? {
            RtValue::F32(value) => Some(value).filter(|value| value.is_finite()),
            RtValue::I32(value) => Some(value as f32),
            _ => None,
        }
    }

    /// Starts `target` gliding to `to`; false, leaving it, when its clock's
    /// ramps have no room. One of the piece's own controls glides alone,
    /// each of its settings beside it, so a hand on one stops that one.
    fn glide_to(
        &mut self,
        target: &ControlTarget,
        to: RtValue,
        (standing, over): (Standing, Over),
        ramps: &mut Ramps,
    ) -> bool {
        let (to, integer) = match to {
            RtValue::I32(to) => (to as f32, true),
            RtValue::F32(to) => (to, false),
            _ => return false,
        };
        let Some(from) = self.stands(target) else {
            return false;
        };
        let alone = self.moves_settings(target.module_idx);
        let glide = Glide {
            target: *target,
            standing,
            integer,
            alone,
        };
        if !ramps.start_glide(glide, over.clock, over.course(from, to)) {
            return false;
        }
        let setting = |graph: &Self, position| {
            let own = graph.piece_at(target.module_idx).filter(|_| alone)?;
            own.moved_by(target.control, to, position)
        };
        let mut position = 0;
        while let Some(moved) = setting(self, position) {
            position += 1;
            let target = ControlTarget {
                module_idx: moved.module,
                control: moved.control,
                ..*target
            };
            let course = match (self.stands(&target), moved.value) {
                (Some(from), RtValue::F32(to)) => over.course(from, to),
                _ => continue,
            };
            let glide = Glide {
                target,
                alone: false,
                ..glide
            };
            if !ramps.start_glide(glide, over.clock, course) {
                self.put(moved.module, moved.control, moved.value);
            }
        }
        true
    }

    /// Writes `value` to `control` of the module at `module_idx`, holding
    /// nothing; false when it refuses.
    fn put(&mut self, module_idx: usize, control: ControlIndex, value: RtValue) -> bool {
        let Some((_, instance)) = self.modules.get_index_mut(module_idx) else {
            return false;
        };
        take_automation(instance.module_mut());
        apply_declared(instance.module_mut(), control, value).is_ok()
    }

    /// Whether `glide` still holds its control: one of the piece's own
    /// gliding alone, whatever took its settings since.
    pub(super) fn holds_glide(&self, glide: &Glide) -> bool {
        let Glide {
            target, standing, ..
        } = glide;
        if !glide.alone {
            return self.kept(target, *standing);
        }
        let declared = (self.modules.get_index(target.module_idx))
            .and_then(|(_, instance)| instance.module().declared());
        declared.is_some_and(|(_, cells)| cells.holds.kept(target.control, *standing))
    }

    /// Writes `value` for `glide`, after what is staged on its module;
    /// false when its control refuses it.
    pub(super) fn put_glide(&mut self, glide: &Glide, value: f32, outcomes: &mut Outcomes) -> bool {
        let Glide {
            target, integer, ..
        } = glide;
        if let Some((_, instance)) = self.modules.get_index_mut(target.module_idx) {
            flush_staged(instance.module_mut(), outcomes);
        }
        let value = match integer {
            true => RtValue::I32(value.round() as i32),
            false => RtValue::F32(value),
        };
        self.put(target.module_idx, target.control, value)
    }
}

impl Over {
    /// The line from `from` to `to` over its beats.
    fn course(&self, from: f32, to: f32) -> BeatRamp {
        BeatRamp::new(from, to, self.start, self.beats, self.beats_before)
    }
}

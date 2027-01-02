//! What a direction may change, and to what.
//!
//! A change names a setting, a module's control or one of the piece's own,
//! and exactly one of `to`, `by` and `between`. What a list may hold is
//! refused here and nowhere else, and read here too as what firing it does
//! ([`goal`]), so what loads is what plays.
//!
//! A direction reaches only what sounds: a number, a switch or a choice the
//! audio thread applies. It never reaches a read-only control, text, or
//! what drives a script or an agent ([`ControlDecl::host`]), through a
//! development's key or a control of the piece's own or not, and never fires another direction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use indexmap::IndexMap;

use super::{Direction, DirectionChange};
use crate::control_request::{
    Automation, ControlCells, ControlDecl, ControlIndex, DeclKind, RtValue, Writer,
};
use crate::invention::format::ControlRange;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::shown_controls::moves::PIECE;
use crate::invention::shown_controls::{surface_has, ControlMove, ShownControl};
use crate::traits::exact_number::json_scalar;

/// What firing a direction does to one setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Goal {
    /// Takes this value.
    To(RtValue),
    /// Moves by this much, within its range.
    By(f32),
    /// Takes a value picked from here to there.
    Between(f32, f32),
}

/// Refuses `direction`, named `named`, unless firing it can make each of
/// its changes: in a piece listing `shown` controls and `directions`, read
/// against the built `surfaces` of the modules it has.
pub(crate) fn refuse(
    named: &str,
    direction: &Direction,
    (shown, directions): (&[ShownControl], &[Direction]),
    has_module: &dyn Fn(&str) -> bool,
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
) -> Result<(), String> {
    if direction.plays() && has_module(PIECE) {
        return Err(format!(
            "{named}: '{PIECE}' is what the piece's own controls are reached by, so no \
             module can have that id: rename the module '{PIECE}'"
        ));
    }
    let mut seen = HashSet::new();
    for change in &direction.changes {
        let alias = format!("{}.{}", change.module, change.control);
        let because = |why: String| format!("{named} changing '{alias}': {why}");
        let refusal = |why: String| Err(because(why));
        if !seen.insert((&change.module, &change.control)) {
            return refusal("it changes that setting more than once".to_string());
        }
        if change.module == PIECE {
            let key = &change.control;
            if let Some(own) = own_control(shown, key) {
                goal(change, &own_decl(own), None).map_err(because)?;
                let runs = |setting: &ControlMove| {
                    let found = surfaces.get(&setting.module)?;
                    found.declaration(&setting.control)
                };
                let mut moved = own.moves.iter().flatten().filter_map(runs);
                if moved.any(|found| found.decl.host) {
                    return refusal(HOST.to_string());
                }
                continue;
            }
            if directions.iter().any(|other| other.control == *key) {
                return refusal("a direction cannot fire a direction".to_string());
            }
            return refusal(format!("the piece has no control '{key}' of its own"));
        }
        if !has_module(&change.module) {
            return refusal(format!("the piece has no module '{}'", change.module));
        }
        let surface = surfaces.get(&change.module);
        let Some(surface) = surface.filter(|surface| surface_has(surface, &change.control)) else {
            return refusal(format!(
                "module '{}' has no control '{}'",
                change.module, change.control
            ));
        };
        if surface.refuses_writes(&change.control) {
            return refusal("it is read-only".to_string());
        }
        let Some(found) = surface.declaration(&change.control) else {
            return refusal(UNCHANGEABLE.to_string());
        };
        goal(change, &found.decl, found.narrowed).map_err(because)?;
    }
    refuse_overlap(named, direction, shown, surfaces)
}

/// Refuses `direction` when two of its changes reach one setting: one of the
/// piece's own controls moves it, or a development's key reaches it. (A
/// choice reached by two keys is not seen.)
fn refuse_overlap(
    named: &str,
    direction: &Direction,
    shown: &[ShownControl],
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
) -> Result<(), String> {
    let mut reached: HashMap<Reached, &DirectionChange> = HashMap::new();
    for change in &direction.changes {
        let mut reaches = Vec::new();
        let mut reach = |module: &str, control: &str| {
            let found = surfaces.get(module);
            if let Some(found) = found.and_then(|surface| surface.automation(control)) {
                every_reached(&found, &mut reaches);
            }
        };
        match own_control(shown, &change.control).filter(|_| change.module == PIECE) {
            Some(own) => (own.moves.iter().flatten())
                .for_each(|setting| reach(&setting.module, &setting.control)),
            None => reach(&change.module, &change.control),
        }
        if let Some(also) = reaches.iter().find_map(|each| reached.get(each)) {
            return Err(format!(
                "{named} changing '{}.{}': it also changes '{}.{}', and both reach one setting: \
                 change one of them",
                change.module, change.control, also.module, also.control
            ));
        }
        reached.extend(reaches.into_iter().map(|each| (each, change)));
    }
    Ok(())
}

/// A control of one module instance: where its cells are, and which it is.
type Reached = (*const ControlCells, ControlIndex);

/// Adds `found`'s control and every one it reaches in turn to `reaches`.
fn every_reached(found: &Automation, reaches: &mut Vec<Reached>) {
    reaches.push((Arc::as_ptr(&found.cells), found.index));
    for alias in found.aliases.iter().flat_map(|aliases| aliases.iter()) {
        every_reached(alias, reaches);
    }
}

const HOST: &str = "a direction never changes what runs a script or an agent";
const UNCHANGEABLE: &str = "a direction changes a number, a switch or a choice, and this is none";

/// The entry of `shown` declaring the piece's own control `key`.
fn own_control<'a>(shown: &'a [ShownControl], key: &str) -> Option<&'a ShownControl> {
    (shown.iter()).find(|entry| entry.is_own() && entry.control == key)
}

/// What the piece's own control `own` is, as a change reads it.
fn own_decl(own: &ShownControl) -> ControlDecl {
    let (min, max) = own.own_range();
    ControlDecl::new("", DeclKind::Number { min, max }, RtValue::F32(min), "")
}

/// Whether the setting `change` names is still there: one of the piece's own
/// as `shown` lists them, or a module's that `has` says it has.
pub(crate) fn kept(
    change: &DirectionChange,
    shown: &[ShownControl],
    has: impl Fn(&str, &str) -> bool,
) -> bool {
    match change.module == PIECE {
        true => own_control(shown, &change.control).is_some(),
        false => has(&change.module, &change.control),
    }
}

/// What `change` does to the control `decl` declares, which the piece holds
/// within `narrowed`; or why it cannot.
pub(crate) fn goal(
    change: &DirectionChange,
    decl: &ControlDecl,
    narrowed: Option<(f32, f32)>,
) -> Result<Goal, String> {
    if decl.writer == Writer::Telemetry {
        return Err("it is read-only".to_string());
    }
    if decl.host {
        return Err(HOST.to_string());
    }
    if decl.kind == DeclKind::Payload || decl.reader.is_some() || decl.part.is_some() {
        return Err(UNCHANGEABLE.to_string());
    }
    let number = Number::of(decl, narrowed);
    match (&change.to, change.by, change.between) {
        (Some(to), None, None) => {
            let value = json_scalar(to).ok_or("`to` is not a number, a switch or a choice")?;
            let value = decl.coerce(&value)?;
            match (value, &number) {
                (RtValue::F32(to), Some(number)) => number.holds("`to`", to)?,
                (RtValue::I32(to), Some(number)) => number.holds("`to`", to as f32)?,
                _ => {}
            }
            Ok(Goal::To(value))
        }
        (None, Some(by), None) => {
            let number = number.filter(|_| !decl.event);
            let number = number.ok_or("`by` moves a number, and this is not one")?;
            let by = by as f32;
            if !by.is_finite() {
                return Err(format!(
                    "`by` is {by}, which is not a number it can move by"
                ));
            }
            number.counts("`by`", by)?;
            Ok(Goal::By(by))
        }
        (None, None, Some(ControlRange { min, max })) => {
            let number = number.filter(|_| !decl.event);
            let number = number.ok_or("`between` picks a number, and this is not one")?;
            let (min, max) = (min as f32, max as f32);
            if (min..=max).is_empty() {
                return Err(
                    "`between` needs a `min` and a `max`, and no `min` above its `max`".into(),
                );
            }
            number.holds("the `min` of `between`", min)?;
            number.holds("the `max` of `between`", max)?;
            number.counts("the `min` of `between`", min)?;
            number.counts("the `max` of `between`", max)?;
            Ok(Goal::Between(min, max))
        }
        _ => Err("it takes exactly one of `to`, `by` and `between`".to_string()),
    }
}

/// What a number control holds.
pub(crate) struct Number {
    pub(crate) min: f32,
    pub(crate) max: f32,
    /// Whole numbers only.
    pub(crate) whole: bool,
}

impl Number {
    /// What the control `decl` declares holds while the piece holds it
    /// within `narrowed`; `None` when it is not a number.
    pub(crate) fn of(decl: &ControlDecl, narrowed: Option<(f32, f32)>) -> Option<Self> {
        let (min, max, whole) = match decl.kind {
            DeclKind::Number { min, max } => (min, max, decl.whole),
            DeclKind::Integer { min, max } => (min as f32, max as f32, true),
            _ => return None,
        };
        let (from, to) = narrowed.unwrap_or((min, max));
        Some(Self {
            min: min.max(from),
            max: max.min(to),
            whole,
        })
    }

    /// The value it can hold that is nearest to `value`.
    pub(crate) fn nearest(&self, value: f32) -> f32 {
        let held = value.max(self.min).min(self.max);
        if self.whole {
            held.round()
        } else {
            held
        }
    }

    /// Refuses `value`, called `what`, outside the range.
    fn holds(&self, what: &str, value: f32) -> Result<(), String> {
        let Self { min, max, .. } = *self;
        match (min..=max).contains(&value) {
            true => Ok(()),
            false => Err(format!(
                "{what} is {value}, which is outside its range, {min} to {max}"
            )),
        }
    }

    /// Refuses a fraction of a whole number.
    fn counts(&self, what: &str, value: f32) -> Result<(), String> {
        match self.whole && value.fract() != 0.0 {
            true => Err(format!("{what} is {value}, and it holds whole numbers")),
            false => Ok(()),
        }
    }
}

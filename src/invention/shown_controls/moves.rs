//! The controls a piece declares of its own: each moves several settings at
//! once.
//!
//! An entry with `moves` names no module. It is a control the piece itself
//! has, reached as module [`PIECE`] with the entry's `control` as its key,
//! so "Intensity" is `piece.intensity`. Each of its `moves` names a setting,
//! a module's control, and the `target_range` the control's own range lands
//! on there.
//!
//! What a list may declare is refused here and nowhere else. A setting
//! follows the rule a development's `target_range` does (see
//! `development::entries`): a continuous number, moved within its own range,
//! or within the one the same list narrows it to. No control moves another
//! of the piece's own, which rules out loops and says in one place what
//! moves a setting.

use std::collections::HashSet;

use indexmap::IndexMap;

use super::{surface_has, ShownControl};
use crate::invention::development::entries::{check_target, target_ends};
use crate::invention::format::{ControlRange, Invention};
use crate::invention::names::breaks_the_line;
use crate::invention::runtime::ControlSurfaceInstance;

/// The module id a piece's own controls are reached by.
pub(crate) const PIECE: &str = "piece";

/// The range of a control that declares none.
const UNIT: ControlRange = ControlRange { min: 0.0, max: 1.0 };

impl ShownControl {
    /// Whether this declares a control of the piece's own.
    pub fn is_own(&self) -> bool {
        self.moves.is_some()
    }

    /// The range a control of the piece's own runs over.
    pub(crate) fn own_range(&self) -> (f32, f32) {
        let range = self.range.unwrap_or(UNIT);
        (range.min as f32, range.max as f32)
    }
}

impl Invention {
    /// Whether the piece declares a control of its own.
    pub(crate) fn has_own_controls(&self) -> bool {
        self.shown_controls.iter().any(ShownControl::is_own)
    }
}

/// Refuses `entry` of the list `shown`, a control of the piece's own,
/// unless it can move each of its settings, read against the built
/// `surfaces` of the modules the piece has.
pub(crate) fn refuse_unmovable(
    shown: &[ShownControl],
    entry: &ShownControl,
    has_module: &dyn Fn(&str) -> bool,
    surfaces: &IndexMap<String, ControlSurfaceInstance>,
) -> Result<(), String> {
    let named = entry.named();
    if has_module(PIECE) {
        return Err(format!(
            "{named}: '{PIECE}' is what the piece's own controls are reached by, so no \
             module can have that id: rename the module '{PIECE}'"
        ));
    }
    let key = &entry.control;
    if key.trim().is_empty() || key.chars().any(breaks_the_line) {
        return Err(format!(
            "{named}: its `control` is blank or holds a control or line-break character"
        ));
    }
    let (min, max) = entry.own_range();
    if !(min.is_finite() && max.is_finite()) || min >= max {
        return Err(format!(
            "{named}: range {min} to {max} needs a finite min below its max"
        ));
    }
    let moves = entry.moves.as_deref().unwrap_or_default();
    if moves.is_empty() {
        return Err(format!(
            "{named}: its `moves` is empty: name at least one setting for it to move"
        ));
    }
    let mut seen = HashSet::new();
    for setting in moves {
        let alias = format!("{}.{}", setting.module, setting.control);
        let named = format!("{named} moving '{alias}'");
        if setting.module == PIECE {
            return Err(format!(
                "{named}: a control of the piece's own cannot move another, or itself: \
                 name the settings themselves"
            ));
        }
        if !seen.insert((&setting.module, &setting.control)) {
            return Err(format!("{named}: it moves that setting more than once"));
        }
        if !has_module(&setting.module) {
            return Err(format!(
                "{named}: the piece has no module '{}'",
                setting.module
            ));
        }
        let surface = (surfaces.get(&setting.module))
            .filter(|surface| surface_has(surface, &setting.control))
            .ok_or_else(|| {
                format!(
                    "{named}: module '{}' has no control '{}'",
                    setting.module, setting.control
                )
            })?;
        let unmoved = || format!("{named}: '{alias}' is not a setting that can be moved");
        let found = (surface.declaration(&setting.control)).ok_or_else(unmoved)?;
        let (from, to) = target_ends(&named, setting.target_range)?;
        check_target(&named, &alias, (from, to), &found.decl)?;
        // Moved as automation moves it (see `PieceControls::on`).
        surface.automation(&setting.control).ok_or_else(unmoved)?;
        let narrowed = (shown.iter())
            .find(|other| other.module == setting.module && other.control == setting.control)
            .and_then(|other| other.range);
        if let Some(ControlRange { min, max }) = narrowed {
            if from.min(to) < min as f32 || from.max(to) > max as f32 {
                return Err(format!(
                    "{named}: target_range {from} to {to} lies outside {min} to {max}, the \
                     range the piece holds '{alias}' within"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "moves_tests.rs"]
mod tests;

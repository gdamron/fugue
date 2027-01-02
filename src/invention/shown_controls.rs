//! The controls a piece asks to show, each with what a person reads for it.
//!
//! A piece may list, in `shown_controls`, the controls it wants a surface to
//! show, in order, each by module id and control key, with an optional
//! `label` ("Brightness" for an oscillator's `frequency`). Which of them a
//! surface can show, and how many, is the surface's rule; the engine keeps
//! the list with the document and gives each listed control its label
//! wherever it lists the running piece's controls.
//!
//! An entry may also give a `range` to hold its control within: the one
//! part of the list that changes what plays (see [`ranges`]). It belongs to
//! the piece's document, so showing, hiding or pinning a control on a
//! surface never lifts it. Only this document's own list counts: used as a
//! development, a document narrows with the ranges of its `controls`.
//!
//! An entry may instead declare a control of the piece's own, which moves
//! several settings together (see [`moves`]). Like a range, it is part of
//! what plays, and only of the piece whose document declares it.
//!
//! The rest of the list is presentation, like the [layout](super::layout) and a
//! module's [name](super::names): it builds nothing, a reload that changes
//! only the list rebuilds nothing, and an older core ignores it and drops it
//! when it saves, so only a `range` or `moves` raises
//! `minimum_core_version`. Unlike them, a list that cannot be read is
//! refused rather than dropped: a label that is blank, longer than
//! [`MAX_LABEL_CHARS`] or holds a control or line-break character, an entry
//! naming a module the piece lacks or a control its module does not have,
//! and a control listed twice each refuse the document, naming the module
//! and the control. Removing a module drops its entries, replacing it with
//! a module of another type drops them too, and replacing it with one of
//! its type drops each naming a control the new module lacks, so an edit
//! never leaves a list the piece refuses. What moves one of those controls
//! goes the same way.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::directions::Direction;
use super::format::{ControlRange, Invention};
use super::names::breaks_the_line;
use super::runtime::ControlSurfaceInstance;
use crate::ControlMeta;

/// The longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 32;

/// One control a piece asks to show: a module's, or one of the piece's own.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
#[serde(try_from = "Written", into = "Written")]
pub struct ShownControl {
    /// The module's id: `piece` for a control of the piece's own, which its
    /// document writes without one.
    pub module: String,
    /// The control's key.
    pub control: String,
    /// What a person reads for the control, in place of its type's label.
    pub label: Option<String>,
    /// The range to hold it within, no wider than its module's own (see
    /// [`ranges`]); for one of the piece's own, the range it runs over, 0
    /// to 1 when `None`.
    pub range: Option<ControlRange>,
    /// Where one of the piece's own stands as the piece loads: where its
    /// first setting puts it when `None`.
    pub value: Option<f64>,
    /// The settings it moves together, which make it a control of the
    /// piece's own (see [`moves`]).
    pub moves: Option<Vec<ControlMove>>,
}

pub(crate) mod moves;
pub(crate) mod ranges;
mod written;
pub use written::ControlMove;
use written::Written;

impl ShownControl {
    pub(super) fn named(&self) -> String {
        format!("shown_controls entry {}.{}", self.module, self.control)
    }
}

/// Why `label` cannot label a control, if it cannot.
pub(super) fn label_refusal(label: &str) -> Option<String> {
    if label.trim().is_empty() {
        return Some("its label is blank".to_string());
    }
    if label.chars().count() > MAX_LABEL_CHARS {
        return Some(format!(
            "its label is longer than {MAX_LABEL_CHARS} characters"
        ));
    }
    if label.chars().any(breaks_the_line) {
        return Some("its label holds a control or line-break character".to_string());
    }
    None
}

impl Invention {
    /// The label the piece declares for control `key` of module `id`.
    pub fn shown_label(&self, id: &str, key: &str) -> Option<&str> {
        (self.shown_controls.iter())
            .find(|entry| entry.module == id && entry.control == key)
            .and_then(|entry| entry.label.as_deref())
    }

    /// Refuses a list that cannot be read: a label that cannot label a
    /// control, a module the piece lacks, a control listed twice, or a
    /// control its module's built surface (in `surfaces`) does not have.
    pub(crate) fn refuse_unreadable_shown(
        &self,
        surfaces: &IndexMap<String, ControlSurfaceInstance>,
    ) -> Result<(), String> {
        let mut seen = HashSet::new();
        for entry in &self.shown_controls {
            let refusal = |why: String| Err(format!("{}: {why}", entry.named()));
            if let Some(why) = entry.label.as_deref().and_then(label_refusal) {
                return refusal(why);
            }
            if !seen.insert((&entry.module, &entry.control)) {
                return refusal("the control is listed more than once".to_string());
            }
            if entry.is_own() {
                let has_module = |id: &str| self.modules.iter().any(|spec| spec.id == id);
                moves::refuse_unmovable(&self.shown_controls, entry, &has_module, surfaces)?;
                continue;
            }
            if entry.value.is_some() {
                return refusal(
                    "only a control with `moves` declares a `value`: a module's control \
                     starts at its module's own"
                        .to_string(),
                );
            }
            if !self.modules.iter().any(|spec| spec.id == entry.module) {
                return refusal(format!("the piece has no module '{}'", entry.module));
            }
            let has = (surfaces.get(&entry.module))
                .is_some_and(|surface| surface_has(surface, &entry.control));
            if !has {
                return refusal(format!(
                    "module '{}' has no control '{}'",
                    entry.module, entry.control
                ));
            }
        }
        Ok(())
    }

    /// Gives each of `controls`, module `id`'s as listed, the label the
    /// piece declares for it, and each direction what it means.
    pub(crate) fn label_controls(&self, id: &str, controls: &mut [ControlMeta]) {
        label((&self.shown_controls, &self.directions), id, controls);
    }

    /// Drops the entries listing a control of module `id` that it no longer
    /// `has`, or any once it is `retyped`, and what moves one it no longer
    /// has: a control of the piece's own left with nothing to move goes with
    /// it. One moves what a module of another type calls the same. So does a
    /// direction, which keeps its words when nothing is left for it to change.
    pub(crate) fn forget_shown(&mut self, id: &str, retyped: bool, has: impl Fn(&str) -> bool) {
        let kept = |module: &str, control: &str| module != id || has(control);
        self.shown_controls
            .retain_mut(|entry| match &mut entry.moves {
                Some(moves) => {
                    moves.retain(|setting| kept(&setting.module, &setting.control));
                    !moves.is_empty()
                }
                None => entry.module != id || (!retyped && has(&entry.control)),
            });
        self.forget_changes(id, has);
    }
}

/// Whether a module whose built surface is `surface` has control `key`:
/// one it lists, or one it declares but lists only while a count reaches
/// it (a melody's `degree.5` while its `degree_count` is 3). A write that
/// lowers the count then leaves a list naming that control readable, and
/// the control is listed again once the count rises.
pub(crate) fn surface_has(surface: &ControlSurfaceInstance, key: &str) -> bool {
    surface.controls().iter().any(|meta| meta.key == key) || surface.declaration(key).is_some()
}

/// Gives each of `controls`, module `id`'s as listed, the label `shown`
/// declares for it, and each of `directions` its label and what it means.
pub(crate) fn label(
    (shown, directions): (&[ShownControl], &[Direction]),
    id: &str,
    controls: &mut [ControlMeta],
) {
    let directions = (id == moves::PIECE).then_some(directions);
    for meta in controls {
        let mut listed = directions.into_iter().flatten();
        let fires = |each: &&Direction| each.plays() && each.control == meta.key;
        if let Some(direction) = listed.find(fires) {
            meta.label = Some(direction.label.clone());
            meta.description = direction.means.clone();
            continue;
        }
        let entry = (shown.iter()).find(|entry| entry.module == id && entry.control == meta.key);
        if let Some(label) = entry.and_then(|entry| entry.label.as_deref()) {
            meta.label = Some(label.to_string());
        }
    }
}

#[cfg(test)]
#[path = "shown_controls_tests.rs"]
mod tests;

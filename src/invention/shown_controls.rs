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
//! The rest of the list is presentation, like the [layout](super::layout) and a
//! module's [name](super::names): it builds nothing, a reload that changes
//! only the list rebuilds nothing, and an older core ignores it and drops it
//! when it saves, so only a `range` raises `minimum_core_version`. Unlike them,
//! a list that cannot be read is refused rather than dropped: a label that
//! is blank, longer than [`MAX_LABEL_CHARS`] or holds a control or
//! line-break character, an entry naming a module the piece lacks or a
//! control its module does not have, and a control listed twice each refuse
//! the document, naming the module and the control. Removing a module drops
//! its entries, replacing it with a module of another type drops them too,
//! and replacing it with one of its type drops each naming a control the
//! new module lacks, so an edit never leaves a list the piece refuses.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::format::{ControlRange, Invention};
use super::names::breaks_the_line;
use super::runtime::ControlSurfaceInstance;
use crate::ControlMeta;

/// The longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 32;

/// One control a piece asks to show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct ShownControl {
    /// The module's id.
    pub module: String,
    /// The control's key.
    pub control: String,
    /// What a person reads for the control, in place of its type's label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The range to hold it within, no wider than its module's own (see
    /// [`ranges`]).
    #[serde(
        default,
        deserialize_with = "super::format::partial_range::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub range: Option<ControlRange>,
}

pub(crate) mod ranges;

impl ShownControl {
    pub(super) fn named(&self) -> String {
        format!("shown_controls entry {}.{}", self.module, self.control)
    }
}

/// Why `label` cannot label a control, if it cannot.
fn label_refusal(label: &str) -> Option<String> {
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
    /// piece declares for it.
    pub(crate) fn label_controls(&self, id: &str, controls: &mut [ControlMeta]) {
        label(&self.shown_controls, id, controls);
    }

    /// Drops the entries listing a control of module `id`.
    pub(crate) fn forget_shown(&mut self, id: &str) {
        self.shown_controls.retain(|entry| entry.module != id);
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
/// declares for it.
pub(crate) fn label(shown: &[ShownControl], id: &str, controls: &mut [ControlMeta]) {
    for meta in controls {
        let entry = (shown.iter()).find(|entry| entry.module == id && entry.control == meta.key);
        if let Some(label) = entry.and_then(|entry| entry.label.as_deref()) {
            meta.label = Some(label.to_string());
        }
    }
}

#[cfg(test)]
#[path = "shown_controls_tests.rs"]
mod tests;

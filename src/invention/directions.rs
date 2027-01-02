//! The directions a piece offers: what its author calls a way for it to go
//! ("Calmer"), and what each means.
//!
//! A piece may list up to [`MAX_DIRECTIONS`] `directions`, in order. Each
//! has a `control`, its key, a `label` and `means`, the words a person and
//! an agent read for it. One with `changes` also says exactly what it does:
//! it is then a control of the piece's own that fires once, reached as
//! `piece.<control>`, and firing it changes the settings its `changes` name,
//! all at once or gliding `over_beats` (see [`changes`]). One without says
//! only what it means, for whoever plays the piece to carry out.
//!
//! Like the [shown controls](super::shown_controls), a list that cannot be
//! read refuses the document, naming the direction. Only the piece whose
//! document lists them has them: a document used as a development brings
//! none of its own. Words are presentation, and an older core ignores and
//! drops them; changes are part of what plays, so they raise
//! `minimum_core_version`.
//!
//! Removing a module drops the changes naming it, so an edit never leaves a
//! list the piece refuses. A direction left with none keeps its words.

use std::collections::HashSet;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::format::{partial_range, ControlRange, Invention};
use super::names::breaks_the_line;
use super::runtime::ControlSurfaceInstance;
use super::shown_controls::label_refusal;

pub(crate) mod changes;

/// The most directions a piece lists.
pub const MAX_DIRECTIONS: usize = 8;

/// The longest `means`, in characters.
pub const MAX_MEANS_CHARS: usize = 160;

/// The most beats a direction glides over.
pub const MAX_DIRECTION_BEATS: f64 = 64.0;

/// A way for the piece to go, as its author names and defines it.
///
/// One left without a `control`, a `label` or `means` reads with it blank,
/// for the loader to refuse by the direction's name.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct Direction {
    /// Its key: with `changes`, writing `true` to `piece.<control>` fires
    /// it.
    #[cfg_attr(feature = "rpc-schema", schemars(required))]
    #[serde(default)]
    pub control: String,
    /// What a person reads for it, at most 32 characters.
    #[cfg_attr(feature = "rpc-schema", schemars(required))]
    #[serde(default)]
    pub label: String,
    /// What it does to the music, in words, at most 160 characters.
    #[cfg_attr(feature = "rpc-schema", schemars(required))]
    #[serde(default)]
    pub means: String,
    /// What firing it changes. Left out, it is words only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<DirectionChange>,
    /// How many beats its numbers take to arrive, at most 64, on the
    /// piece's main clock. Left out or 0, they change at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over_beats: Option<f64>,
}

/// One setting a direction changes: to a value, by an amount, or to
/// somewhere between two values. Exactly one of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct DirectionChange {
    /// The setting's module: `piece` for a control of the piece's own.
    pub module: String,
    /// The setting's control key.
    pub control: String,
    /// The value it takes: a number, a switch's `true` or `false`, or a
    /// choice's option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Value>,
    /// How far the number moves, stopping at the end of its range.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<f64>,
    /// The range the number is picked from at random, anew each time.
    #[serde(
        default,
        deserialize_with = "partial_range::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub between: Option<ControlRange>,
}

impl Direction {
    /// Whether it says what it changes, so firing it does something.
    pub fn plays(&self) -> bool {
        !self.changes.is_empty()
    }

    /// How a refusal names it, `position` in its list.
    fn named(&self, position: usize) -> String {
        match self.control.trim() {
            "" => format!("direction {}", position + 1),
            control => format!("direction '{control}'"),
        }
    }

    /// Why what it says of itself cannot be read, if it cannot.
    fn words_refusal(&self) -> Option<String> {
        if self.control.trim().is_empty() {
            return Some("its `control` is blank".to_string());
        }
        if self.control.chars().any(breaks_the_line) {
            return Some("its `control` holds a control or line-break character".to_string());
        }
        if let Some(why) = label_refusal(&self.label) {
            return Some(why);
        }
        if self.means.trim().is_empty() {
            return Some("its `means` is blank".to_string());
        }
        if self.means.chars().count() > MAX_MEANS_CHARS {
            return Some(format!(
                "its `means` is longer than {MAX_MEANS_CHARS} characters"
            ));
        }
        if self.means.chars().any(breaks_the_line) {
            return Some("its `means` holds a control or line-break character".to_string());
        }
        None
    }
}

impl Invention {
    /// Whether the piece has a control to fire: a direction with changes.
    pub(crate) fn has_playing_directions(&self) -> bool {
        self.directions.iter().any(Direction::plays)
    }

    /// Refuses a list of directions that cannot be read or carried out,
    /// each change read against the built `surfaces` of the modules the
    /// piece has.
    pub(crate) fn refuse_unreadable_directions(
        &self,
        surfaces: &IndexMap<String, ControlSurfaceInstance>,
    ) -> Result<(), String> {
        let own: HashSet<&str> = (self.shown_controls.iter())
            .filter(|entry| entry.is_own())
            .map(|entry| entry.control.as_str())
            .collect();
        let has_clock = !self.summary_clocks().is_empty();
        let has_module = |id: &str| self.modules.iter().any(|spec| spec.id == id);
        let mut seen = HashSet::new();
        for (position, direction) in self.directions.iter().enumerate() {
            let named = direction.named(position);
            let refusal = |why: String| Err(format!("{named}: {why}"));
            if position >= MAX_DIRECTIONS {
                return refusal(format!(
                    "a piece has at most {MAX_DIRECTIONS} directions, and this one lists {}",
                    self.directions.len()
                ));
            }
            if let Some(why) = direction.words_refusal() {
                return refusal(why);
            }
            if !seen.insert(&direction.control) {
                return refusal("another direction has the same `control`".to_string());
            }
            if own.contains(direction.control.as_str()) {
                return refusal(
                    "one of the piece's own controls has the same `control`".to_string(),
                );
            }
            if let Some(beats) = direction.over_beats {
                if !(0.0..=MAX_DIRECTION_BEATS).contains(&beats) {
                    return refusal(format!(
                        "`over_beats` is {beats}: it runs from 0 to {MAX_DIRECTION_BEATS}"
                    ));
                }
                if beats > 0.0 && !has_clock {
                    return refusal(
                        "`over_beats` needs a clock to count beats on, and the piece has none"
                            .to_string(),
                    );
                }
            }
            changes::refuse(
                &named,
                direction,
                (&self.shown_controls, &self.directions),
                &has_module,
                surfaces,
            )?;
        }
        Ok(())
    }

    /// Drops each change naming a control of module `id` that it no longer
    /// `has`, or one of the piece's own controls it took with it, and the
    /// beats of a piece left without a clock to count them on.
    pub(super) fn forget_changes(&mut self, id: &str, has: impl Fn(&str) -> bool) {
        let has_clock = !self.summary_clocks().is_empty();
        let shown = &self.shown_controls;
        for direction in &mut self.directions {
            (direction.changes).retain(|change| {
                changes::kept(change, shown, |module, key| module != id || has(key))
            });
            if !has_clock {
                direction.over_beats = None;
            }
        }
    }
}

#[cfg(test)]
#[path = "directions_tests.rs"]
mod tests;

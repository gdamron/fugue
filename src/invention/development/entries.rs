//! What a development's control entries declare for their name beyond a
//! range: a `target_range` that maps the name onto its inner control, and
//! the `description`, `unit` and `scale` the name lists.
//!
//! A name's `range` is what the player sees. An entry with a `target_range`
//! receives the name's value mapped, ends to ends, into its inner control's
//! units, linearly or by ratio (`scale: "log"`, see [`TargetMap`]); an
//! entry without one receives it unchanged. A name with a mapped entry
//! keeps its value in its own cell, since no inner control holds it.
//!
//! What the name lists is its own where an entry declares it (several
//! entries must agree), else borrowed from its first entry's target only
//! when that entry is unmapped: a mapped first entry's target is in other
//! units, so the name then has no unit or description, and a linear
//! scale. `scale` on an unmapped entry is the name's display scale; on a
//! mapped one it shapes only that entry's map.

use std::collections::HashMap;

use crate::control_request::{ControlDecl, DeclKind, MapScale, TargetMap};
use crate::invention::format::ControlRange;
use crate::invention::DevelopmentControl;
use crate::{ControlScale, Invention};

/// What the entries of one name declare (see the module docs).
#[derive(Default)]
pub(super) struct Name<'a> {
    pub(super) description: Option<&'a str>,
    pub(super) unit: Option<&'a str>,
    /// The display scale an unmapped entry declares.
    pub(super) scale: Option<ControlScale>,
    /// Whether any entry has a `target_range`.
    pub(super) mapped: bool,
    /// Whether its first entry has one: the name then borrows nothing.
    pub(super) first_mapped: bool,
}

/// What each name of a development's definition declares, found in one
/// pass, with the first flaw found among them.
pub(super) struct Entries<'a> {
    names: HashMap<&'a str, Name<'a>>,
    flaw: Option<String>,
}

impl<'a> Entries<'a> {
    pub(super) fn of(development: &str, definition: &'a Invention) -> Self {
        let mut names: HashMap<&'a str, Name<'a>> = HashMap::new();
        let mut flaw = None;
        for control in &definition.controls {
            let first = !names.contains_key(control.name.as_str());
            let name = names.entry(&control.name).or_default();
            let mapped = control.target_range.is_some();
            name.mapped |= mapped;
            if first {
                name.first_mapped = mapped;
            }
            let found = agree(
                &mut name.description,
                control.description.as_deref(),
                "descriptions",
            )
            .and_then(|()| agree(&mut name.unit, control.unit.as_deref(), "units"))
            .and_then(|()| match (mapped, control.scale.as_deref()) {
                (false, Some(word)) => {
                    let scale = match scale_of(word) {
                        Some(MapScale::Log) => ControlScale::Log,
                        _ => ControlScale::Linear,
                    };
                    agree(&mut name.scale, Some(scale), "scales")
                }
                _ => Ok(()),
            });
            let found = found.map_err(|what| {
                format!(
                    "Development '{development}' control '{}' entry '{}.{}': its \
                     entries declare different {what}",
                    control.name, control.module, control.control
                )
            });
            if let (Err(why), None) = (found, &flaw) {
                flaw = Some(why);
            }
        }
        Self { names, flaw }
    }

    /// The first flaw among the names: entries disagreeing on what their
    /// name lists.
    pub(super) fn check(&self) -> Result<(), String> {
        self.flaw.clone().map_or(Ok(()), Err)
    }

    pub(super) fn get(&self, name: &str) -> Option<&Name<'a>> {
        self.names.get(name)
    }

    /// Whether `name` has a mapped entry.
    pub(super) fn mapped(&self, name: &str) -> bool {
        self.get(name).is_some_and(|name| name.mapped)
    }
}

/// Keeps `declared` in `held` when nothing is held yet, or refuses it
/// (naming `what`) when it differs from what is.
fn agree<T: PartialEq + Copy>(
    held: &mut Option<T>,
    declared: Option<T>,
    what: &'static str,
) -> Result<(), &'static str> {
    match (held.as_ref(), declared) {
        (_, None) => Ok(()),
        (None, Some(declared)) => {
            *held = Some(declared);
            Ok(())
        }
        (Some(held), Some(declared)) if *held == declared => Ok(()),
        _ => Err(what),
    }
}

/// The scale a word names: `linear` or `log`.
fn scale_of(word: &str) -> Option<MapScale> {
    match word {
        "linear" => Some(MapScale::Linear),
        "log" => Some(MapScale::Log),
        _ => None,
    }
}

/// How `control`, an entry of `development` whose name declares `range`,
/// maps the name onto its inner control: `None` for an unmapped entry. Refuses
/// what can be told from the entry alone: a scale that is neither `linear`
/// nor `log`, a `target_range` without a name `range` spanning something
/// or that spans nothing itself, and a `log` map with an end at or below
/// zero.
pub(super) fn entry_map(
    development: &str,
    control: &DevelopmentControl,
    range: Option<(f32, f32)>,
) -> Result<Option<TargetMap>, String> {
    let alias = format!("{}.{}", control.module, control.control);
    let entry = named(development, &control.name, &alias);
    let scale = match control.scale.as_deref() {
        None => MapScale::Linear,
        Some(word) => scale_of(word)
            .ok_or_else(|| format!("{entry}: scale '{word}' is neither 'linear' nor 'log'"))?,
    };
    let Some(target) = control.target_range else {
        return Ok(None);
    };
    let Some((min, max)) = range else {
        let (from, to) = (target.min, target.max);
        return Err(format!(
            "{entry}: a target_range ({from} to {to}) needs the name to declare a range, \
             the one the control shows"
        ));
    };
    if !(min.is_finite() && max.is_finite()) || min >= max {
        return Err(format!(
            "{entry}: a target_range needs the name's range to run from a finite min \
             below its max, not {min} to {max}"
        ));
    }
    let (from, to) = target_ends(&entry, target)?;
    if scale == MapScale::Log && (from <= 0.0 || to <= 0.0) {
        return Err(format!(
            "{entry}: a log map needs both ends of its target_range above zero, \
             not {from} to {to}"
        ));
    }
    Ok(Some(TargetMap::new((min, max), (from, to), scale)))
}

/// The ends of `target`, a `target_range` declared by what `entry` names,
/// as controls hold them, unless they span nothing.
pub(in crate::invention) fn target_ends(
    entry: &str,
    target: ControlRange,
) -> Result<(f32, f32), String> {
    let (from, to) = (target.min as f32, target.max as f32);
    if !(from.is_finite() && to.is_finite()) || from == to {
        return Err(format!(
            "{entry}: target_range {from} to {to} needs two different, finite ends"
        ));
    }
    Ok((from, to))
}

/// How a refusal names entry `alias` of `development`'s control `name`.
pub(super) fn named(development: &str, name: &str, alias: &str) -> String {
    format!("Development '{development}' control '{name}' entry '{alias}'")
}

/// Refuses the target range `from` to `to`, declared by what `entry` names
/// (see [`named`]; a control of a piece's own declares them too), unless
/// `alias`, the control `decl` declares, is a continuous number whose own
/// range holds it.
pub(in crate::invention) fn check_target(
    entry: &str,
    alias: &str,
    (from, to): (f32, f32),
    decl: &ControlDecl,
) -> Result<(), String> {
    let DeclKind::Number { min, max } = decl.kind else {
        return Err(format!(
            "{entry}: a target_range maps only onto a continuous number control, and \
             '{alias}' is not one"
        ));
    };
    if decl.whole || decl.event {
        return Err(format!(
            "{entry}: a target_range maps only onto a continuous number control, and \
             '{alias}' holds {}",
            match decl.event {
                true => "an event",
                false => "whole numbers",
            }
        ));
    }
    if from.min(to) < min || from.max(to) > max {
        return Err(format!(
            "{entry}: target_range {from} to {to} lies outside the range of '{alias}', \
             {min} to {max}"
        ));
    }
    Ok(())
}

/// Why the `target_range` of `entry` is refused on `alias`, an inner control
/// that is not declared: its writes reach it on a control thread, never
/// through the development's map.
pub(super) fn undeclared(entry: &str, alias: &str) -> String {
    format!(
        "{entry}: a target_range maps only onto a declared number control, and '{alias}' is \
         not one"
    )
}

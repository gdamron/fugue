//! What a development's control entries declare beyond a range: a
//! `target_range` that maps the name onto its inner control, and the
//! `scale` that map runs by.
//!
//! A name's `range` is what the player sees. An entry with a `target_range`
//! receives the name's value mapped, ends to ends, into its inner control's
//! units, linearly or by ratio (`scale: "log"`, see [`TargetMap`]); an
//! entry without one receives it unchanged. A name with a mapped entry
//! keeps its value in its own cell, since no inner control holds it.

use std::collections::HashMap;

use crate::control_request::{ControlDecl, DeclKind, MapScale, TargetMap};
use crate::invention::DevelopmentControl;
use crate::Invention;

/// Whether the entries of one name map it (see the module docs).
#[derive(Default)]
pub(super) struct Name {
    /// Whether any entry has a `target_range`.
    pub(super) mapped: bool,
    /// Whether its first entry has one: its inner control is then in other
    /// units than the name.
    pub(super) first_mapped: bool,
}

/// Whether each name of a development's definition is mapped, found in one
/// pass.
pub(super) struct Entries<'a> {
    names: HashMap<&'a str, Name>,
}

impl<'a> Entries<'a> {
    pub(super) fn of(definition: &'a Invention) -> Self {
        let mut names: HashMap<&'a str, Name> = HashMap::new();
        for control in &definition.controls {
            let first = !names.contains_key(control.name.as_str());
            let name = names.entry(&control.name).or_default();
            let mapped = control.target_range.is_some();
            name.mapped |= mapped;
            if first {
                name.first_mapped = mapped;
            }
        }
        Self { names }
    }

    pub(super) fn get(&self, name: &str) -> Option<&Name> {
        self.names.get(name)
    }

    /// Whether `name` has a mapped entry.
    pub(super) fn mapped(&self, name: &str) -> bool {
        self.get(name).is_some_and(|name| name.mapped)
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
    let entry = format!(
        "Development '{development}' control '{}' entry '{}.{}'",
        control.name, control.module, control.control
    );
    let scale = match control.scale.as_deref() {
        None => MapScale::Linear,
        Some(word) => scale_of(word)
            .ok_or_else(|| format!("{entry}: scale '{word}' is neither 'linear' nor 'log'"))?,
    };
    let Some(target) = control.target_range else {
        return Ok(None);
    };
    let (from, to) = (target.min as f32, target.max as f32);
    let Some((min, max)) = range else {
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
    if !(from.is_finite() && to.is_finite()) || from == to {
        return Err(format!(
            "{entry}: target_range {from} to {to} needs two different, finite ends"
        ));
    }
    if scale == MapScale::Log && (from <= 0.0 || to <= 0.0) {
        return Err(format!(
            "{entry}: a log map needs both ends of its target_range above zero, \
             not {from} to {to}"
        ));
    }
    Ok(Some(TargetMap::new((min, max), (from, to), scale)))
}

/// Refuses `map`'s target range, for entry `alias` of `development`'s
/// control `name`, unless the inner control `decl` declares is a
/// continuous number whose own range holds it.
pub(super) fn check_target(
    development: &str,
    name: &str,
    alias: &str,
    control: &DevelopmentControl,
    decl: &ControlDecl,
) -> Result<(), String> {
    let entry = format!("Development '{development}' control '{name}' entry '{alias}'");
    let Some(target) = control.target_range else {
        return Ok(());
    };
    let (from, to) = (target.min as f32, target.max as f32);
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

/// Why a `target_range` is refused on `alias`, an inner control that is not
/// declared: its writes reach it on a control thread, never through the
/// development's map.
pub(super) fn undeclared(development: &str, name: &str, alias: &str) -> String {
    format!(
        "Development '{development}' control '{name}' entry '{alias}': a target_range \
         maps only onto a declared number control, and '{alias}' is not one"
    )
}

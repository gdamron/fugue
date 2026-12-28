//! The ranges a piece narrows the controls it shows to.
//!
//! An entry's `range` holds its control within less than its module does,
//! whoever writes it, for as long as the piece's document lists it. It
//! follows the rule a development's own ranges follow (see
//! `development::ranges`), and is refused on a control another one
//! rewrites whole (a melody's `degree.2`, which `degrees` sets with the
//! rest), whose value would not come through a write to it.
//!
//! A module is built at the held value, not written to it afterwards: a
//! level glides to a write, and would be heard doing so as the piece
//! starts. The document keeps the number as written.

use std::error::Error;

use serde_json::Value;

use super::ShownControl;
use crate::control_request::{ControlIndex, DeclKind, Writer};
use crate::invention::authored_document::{forget_replaced, write_config_control};
use crate::invention::development::ranges;
use crate::invention::load_warnings::{self, Warning};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::Invention;
use crate::module_config::replaced_by;
use crate::{ControlSurface, ControlValue, Module, ModuleBuildResult, ModuleRegistry};

/// How a module is built, as [`ModuleRegistry::build`] does.
pub(crate) type Build =
    fn(&ModuleRegistry, &str, u32, &Value) -> Result<ModuleBuildResult, Box<dyn Error>>;

impl Invention {
    /// The entries narrowing a control of module `id`, if it is of
    /// `module_type`: a module of another type in its place has none.
    pub(crate) fn ranges_of(&self, id: &str, module_type: &str) -> Vec<ShownControl> {
        if !(self.modules.iter()).any(|spec| spec.id == id && spec.module_type == module_type) {
            return Vec::new();
        }
        (self.shown_controls.iter())
            .filter(|entry| entry.module == id && entry.range.is_some())
            .cloned()
            .collect()
    }
}

/// The entries of the list `new` whose control has another range than in
/// `old`, and those of `old` whose range `new` lacks, without it: what a
/// reload from one to the other changes.
pub(crate) fn changed<'a>(
    old: &'a [ShownControl],
    new: &'a [ShownControl],
) -> impl Iterator<Item = ShownControl> + 'a {
    // The range of one of the piece's own controls is its declaration's.
    let narrows = |entry: &&ShownControl| entry.range.is_some() && !entry.is_own();
    let range_in = |list: &[ShownControl], entry: &ShownControl| {
        let mut entries = list.iter();
        entries
            .find(|other| (&other.module, &other.control) == (&entry.module, &entry.control))
            .and_then(|entry| entry.range)
    };
    let given = (new.iter())
        .filter(narrows)
        .filter(move |entry| range_in(old, entry) != entry.range)
        .cloned();
    let lifted = (old.iter())
        .filter(narrows)
        .filter(move |entry| range_in(new, entry).is_none())
        .map(|entry| ShownControl {
            range: None,
            ..entry.clone()
        });
    given.chain(lifted)
}

/// Builds a module as `build` does, starting each control `ranges` narrows
/// within its range, which holds it from then on. Warns of each value it
/// moved. An entry naming a control the module lacks narrows nothing.
pub(crate) fn build_within(
    registry: &ModuleRegistry,
    (module_type, config): (&str, &Value),
    sample_rate: u32,
    ranges: &[ShownControl],
    build: Build,
) -> Result<ModuleBuildResult, Box<dyn Error>> {
    if ranges.is_empty() {
        return build(registry, module_type, sample_rate, config);
    }
    // Where it would start, read off a throwaway instance: a module built
    // to play may open a file.
    let probe = || registry.probe(module_type, sample_rate, config);
    let (probed, _) = load_warnings::collected(probe);
    let mut started = config.clone();
    for entry in ranges {
        let Some(probed) = &probed else { break };
        let Some(range) = entry.narrows(probed)? else {
            continue;
        };
        if let Some((written, held)) = moved(&probed.control_surface, &entry.control, range) {
            let replaced = replaced_by(registry.config_keys(module_type), &entry.control);
            forget_replaced(&mut started, replaced);
            write_config_control(&mut started, &entry.control, &ControlValue::Number(held));
            load_warnings::warn(Warning::new(format!(
                "control '{}' loads at {held}, not {written}: the piece holds it within {} to {}",
                entry.control, range.0, range.1
            )));
        }
    }
    let built = build(registry, module_type, sample_rate, &started)?;
    for entry in ranges {
        let Some(range) = entry.narrows(&built)? else {
            continue;
        };
        let surface = built.control_surface.as_ref().expect("it has the control");
        surface.narrow(&entry.control, Some(range));
        // A control its type does not read from its config is written.
        if let Some((_, held)) = moved(&built.control_surface, &entry.control, range) {
            if let Err(error) = surface.set_control(&entry.control, held.into()) {
                load_warnings::warn(Warning::new(format!(
                    "control '{}' cannot start at {held}, within its range: {error}",
                    entry.control
                )));
            }
        }
    }
    Ok(built)
}

/// Where `range` moves the start of `key`, when it does: the value outside
/// it, and the one to start at. Any of the inner controls a development's
/// `key` reaches may be outside, and all then start at the first's value,
/// held, as in a development's own range. An event starts nowhere (a write
/// would fire it), and telemetry is its module's to write.
fn moved(
    surface: &Option<ControlSurfaceInstance>,
    key: &str,
    (min, max): (f32, f32),
) -> Option<(f32, f32)> {
    let surface = surface.as_ref()?;
    let decl = surface.declaration(key)?.decl;
    if decl.event || decl.writer == Writer::Telemetry {
        return None;
    }
    let holds = surface.read_number(key)?;
    let held = holds.max(min).min(max);
    let outside = match held == holds {
        true => surface.automation(key)?.outside((min, max))?,
        false => holds,
    };
    Some((outside, held))
}

impl ShownControl {
    /// The range this entry narrows its control of `built` to; `None` when
    /// it declares none or the module lacks the control. Refused when the
    /// control cannot take it (see the module docs).
    fn narrows(&self, built: &ModuleBuildResult) -> Result<Option<(f32, f32)>, String> {
        let (Some(range), Some(surface)) = (self.range, &built.control_surface) else {
            return Ok(None);
        };
        if !super::surface_has(surface, &self.control) {
            return Ok(None);
        }
        let (prefix, alias) = (self.named(), format!("{}.{}", self.module, self.control));
        let range = (range.min as f32, range.max as f32);
        let Some(found) = surface.declaration(&self.control) else {
            return Err(ranges::undeclared(&prefix, range, &alias));
        };
        ranges::check(&prefix, range, &alias, &found.decl)?;
        if let Some(whole) = rewritten_by(built.module.module(), surface.as_ref(), &self.control) {
            return Err(format!(
                "{prefix}: a range cannot hold '{alias}', which '{whole}' sets with others"
            ));
        }
        Ok(Some(range))
    }
}

/// The control of `module` whose writes rewrite `key` with others, if any:
/// `key` itself, or the inner control a development's `key` reaches.
fn rewritten_by(module: &dyn Module, surface: &dyn ControlSurface, key: &str) -> Option<String> {
    let (table, cells) = module.declared()?;
    let index = surface.declaration(key)?.index;
    let mut reached = vec![(std::ptr::from_ref(cells), index)];
    module.for_each_alias(index, &mut |_, cells, index| {
        reached.push((std::ptr::from_ref(cells), index));
    });
    (0..table.len() as u16).map(ControlIndex).find_map(|whole| {
        let mut rewrites = false;
        if (table.decl(whole)).is_some_and(|(decl, _)| decl.kind == DeclKind::Payload) {
            module.for_each_alias(whole, &mut |_, cells, index| {
                rewrites |= reached.contains(&(std::ptr::from_ref(cells), index));
            });
        }
        rewrites.then(|| table.key(whole)).flatten()
    })
}

#[cfg(test)]
#[path = "ranges_tests.rs"]
mod tests;

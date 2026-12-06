//! A development's payload writes: a payload key's value built by the
//! inner surface it reaches (a scheduler's resolved schedule), or by each
//! of several (samples, see `fan_out`), and handed on whole, with what a
//! write that is not applied must put back.

use super::control_surface::{AliasedControl, DevelopmentControlSurface};
use super::fan_out::fanned_out;
use super::retarget::reordered;
use crate::invention::declared::{DeclaredSurface, Queued, WriteOptions};
use crate::payload::Payload;
use crate::{ControlSurface, ControlValue};

impl DevelopmentControlSurface {
    /// The payload keys reaching an inner control `key` reaches, `key`
    /// among them when it is one.
    pub(super) fn shared_payload_keys<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a str> {
        // The inner controls `key` reaches, which few keys share.
        let reaches: Vec<(&str, &str)> = (self.controls.iter())
            .filter(|aliased| aliased.meta.key == key)
            .map(|aliased| (aliased.module_id.as_str(), aliased.key.as_str()))
            .collect();
        let reached = move |entry: &AliasedControl| {
            reaches.contains(&(entry.module_id.as_str(), entry.key.as_str()))
        };
        let mut seen = std::collections::HashSet::new();
        (self.controls.iter())
            .filter(move |entry| reached(entry))
            .map(|entry| entry.meta.key.as_str())
            .filter(move |shared| seen.insert(*shared))
            .filter(|shared| self.declared(shared).is_some_and(|d| d.is_payload(shared)))
    }

    /// Writes payload key `key`, whose alias builds the payload (a
    /// scheduler's resolved schedule), or whose aliases each build their
    /// own (a sample, see `fan_out`). Each alias records `value` first, so
    /// the inner order the payload carries counts what it now writes; a
    /// write that is not applied, failing or losing offline as it is
    /// applied, restores what each recorded. A payload key reaches no
    /// undeclared alias, so recording touches nothing else. Under the
    /// writing lock, ranked first (see [`Self::submit`]).
    pub(super) fn write_payload(
        &self,
        declared: &DeclaredSurface,
        (key, value): (&str, ControlValue),
        options: &WriteOptions,
    ) -> Result<Queued, String> {
        // What each alias records now, whichever key or development wrote
        // it last (a nested development shows every key on it as recorded,
        // see `set_undeclared`), and what this one's keys on it read back as:
        // a recording a codec builds from is not what it reads back as.
        let was = (self.aliases(key))
            .map(|(control, surface)| Ok((control, surface, surface.get_control(&control.key)?)))
            .collect::<Result<Vec<_>, String>>()?;
        let shown: Vec<(&str, ControlValue)> = (self.shared_payload_keys(key))
            .filter_map(|shared| Some((shared, self.get_control(shared).ok()?)))
            .collect();
        self.set_undeclared(key, value.clone())?;
        let written = match self.prepare_payload(key, &value) {
            Some(prepared) => prepared
                .and_then(|(payload, shown)| declared.submit_payload(key, payload, shown, options)),
            None => declared.submit(key, value, options),
        };
        // Every effect made before delivery is undone here, and only here.
        if written.as_ref().map_or(true, |queued| queued.lost) {
            for (control, surface, was) in was {
                let _ = surface.set_undeclared(&control.key, was);
            }
            if let Some(declared) = &self.declared {
                for (shared, value) in shown {
                    declared.show_payload(shared, value);
                }
            }
        }
        written
    }

    /// The payload `key` builds from `value` (see
    /// [`ControlSurface::prepare_payload`]), or `None` when `key` is no
    /// payload, or one its aliases' surfaces do not build.
    pub(super) fn prepared_payload(
        &self,
        key: &str,
        value: &ControlValue,
    ) -> Option<Result<(Payload, ControlValue), String>> {
        if !self.declared(key)?.is_payload(key) {
            return None;
        }
        let built = (self.aliases(key))
            .map(|(control, surface)| surface.prepare_payload(&control.key, value))
            .collect::<Option<Vec<_>>>()?;
        let built = built.into_iter().collect::<Result<Vec<_>, String>>();
        Some(built.and_then(|built| {
            let mut built = built.into_iter();
            let (first, shown) = built
                .next()
                .ok_or_else(|| format!("Unknown control: {key}"))?;
            let rest: Vec<Payload> = built.map(|(payload, _)| payload).collect();
            let payload = match rest.is_empty() {
                true => first,
                false => fanned_out(std::iter::once(first).chain(rest).collect()),
            };
            let order = self.order.compute(&self.surfaces);
            Ok((reordered(payload, order), shown))
        }))
    }
}

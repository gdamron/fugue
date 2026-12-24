//! What a development's exposed controls replace (see
//! [`ConfigKey::replacing`]): an exposed key reaching a whole value replaces
//! the exposed keys reaching what that value replaces in the same inner
//! module, so a development exposing a melody's scale and its count records
//! and reloads them as the melody itself does.

use std::collections::HashMap;
use std::sync::OnceLock;

use indexmap::{IndexMap, IndexSet};

#[cfg(debug_assertions)]
use super::declared_controls::DevelopmentControls;
use super::intern::intern;
use crate::audio_thread::ControlLock;
#[cfg(debug_assertions)]
use crate::control_request::{ControlCells, ControlIndex};
use crate::invention::DevelopmentControl;
use crate::module_config::{names, replaced_by, ConfigKey, ConfigKind};
use crate::{Invention, ModuleRegistry};

/// One derived key: its exposed name, kind, and the exposed names it
/// replaces.
type Derived = (String, ConfigKind, Vec<String>);

#[cfg(test)]
thread_local! {
    /// How many times this thread has found a definition's config keys.
    pub(super) static DERIVED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The config keys of a development defined by `definition`, its inner
/// module types read from `registry`: only those replacing others. Its
/// factory finds them once (see `DevelopmentFactory::config_keys`): the
/// names are grouped once here, so a development exposing many names costs
/// one pass over the names for each exposed control that replaces anything.
pub(super) fn config_keys(
    definition: &Invention,
    registry: &ModuleRegistry,
) -> &'static [ConfigKey] {
    #[cfg(test)]
    DERIVED.with(|count| count.set(count.get() + 1));
    // The first module of each id.
    let mut types: HashMap<&str, &str> = HashMap::new();
    for spec in &definition.modules {
        (types.entry(spec.id.as_str())).or_insert(spec.module_type.as_str());
    }
    // Each exposed name's entries, in the order the names first appear.
    let mut by_name: IndexMap<&str, Vec<&DevelopmentControl>> = IndexMap::new();
    for control in &definition.controls {
        by_name
            .entry(control.name.as_str())
            .or_default()
            .push(control);
    }
    let mut derived: IndexMap<&str, (ConfigKind, IndexSet<&str>)> = IndexMap::new();
    for control in &definition.controls {
        let Some(inner) = types
            .get(control.module.as_str())
            .map(|t| registry.config_keys(t))
        else {
            continue;
        };
        let Some(declared) = inner.iter().find(|key| key.key == control.control) else {
            continue;
        };
        let (_, reached) = derived
            .entry(control.name.as_str())
            .or_insert_with(|| (declared.kind, IndexSet::new()));
        let replaces = replaced_by(inner, &control.control);
        if replaces.is_empty() {
            continue;
        }
        // A key fanning out to anything the value does not replace (in
        // another module, say) is only partly replaced: its config holds
        // one value, so it keeps it.
        let within = |entries: &[&DevelopmentControl]| {
            entries.iter().all(|other| {
                other.module == control.module
                    && replaces.iter().any(|key| names(key, &other.control))
            })
        };
        let reaching = (by_name.iter())
            .filter(|(name, entries)| **name != control.name && within(entries))
            .map(|(name, _)| *name);
        reached.extend(reaching);
    }
    let derived = (derived.into_iter())
        .filter(|(_, (_, replaces))| !replaces.is_empty())
        .map(|(name, (kind, replaces))| {
            let replaces = replaces.into_iter().map(str::to_string).collect();
            (name.to_string(), kind, replaces)
        })
        .collect();
    leaked_once(derived)
}

/// `derived` as config keys living as long as a type's own: leaked once per
/// distinct set, so building a development again leaks nothing more.
fn leaked_once(derived: Vec<Derived>) -> &'static [ConfigKey] {
    if derived.is_empty() {
        return &[];
    }
    static INTERNED: OnceLock<ControlLock<Vec<&'static [ConfigKey]>>> = OnceLock::new();
    let mut interned = INTERNED.get_or_init(Default::default).lock().unwrap();
    let same = |keys: &&&'static [ConfigKey]| {
        keys.len() == derived.len()
            && keys
                .iter()
                .zip(&derived)
                .all(|(key, (name, kind, replaces))| {
                    key.key == name
                        && key.kind == *kind
                        && key
                            .replaces
                            .iter()
                            .copied()
                            .eq(replaces.iter().map(String::as_str))
                })
    };
    if let Some(keys) = interned.iter().find(same) {
        return keys;
    }
    let keys = derived.iter().map(|(name, kind, replaces)| ConfigKey {
        key: intern(name),
        kind: *kind,
        replaces: Box::leak(replaces.iter().map(|name| intern(name)).collect()),
    });
    let keys: &'static [ConfigKey] = Box::leak(keys.collect());
    interned.push(keys);
    keys
}

/// Panics unless what each exposed key's writes rewrite in the inner
/// modules it reaches agrees with what `keys` declares it replaces, as the
/// registry checks a module's own table: a rewritten exposed key (every
/// inner control it reaches rewritten) is declared or not held by `config`,
/// and every declared one is rewritten. Inner modules are told apart by
/// their cells, since a type's modules share one table. A key reaching a
/// nested development is left unchecked: its rewrites lie deeper than the
/// keys exposed here reach. For debug builds.
#[cfg(debug_assertions)]
pub(super) fn check_rewrites(
    definition: &Invention,
    name: &str,
    keys: &[ConfigKey],
    config: &serde_json::Value,
    controls: &DevelopmentControls,
    modules: &[crate::GraphModule],
) {
    let (table, _) = controls.declared();
    let module = |index: usize| modules[index].module();
    let cells = |index: usize| {
        module(index)
            .declared()
            .map(|(_, cells)| cells as *const ControlCells)
    };
    let keyed = |index: usize| {
        table
            .decl(ControlIndex(index as u16))
            .map(|(decl, _)| decl.key.as_ref())
    };
    let targets: Vec<Vec<_>> = (0..table.len())
        .map(|index| controls.targets(ControlIndex(index as u16)))
        .map(|targets| targets.into_iter().map(|(m, i)| (cells(m), i)).collect())
        .collect();
    // A key reaching an undeclared control is never wholly
    // rewritten: the walk cannot see it.
    let listed = |key: &str| {
        (definition.controls.iter())
            .filter(|c| c.name == key)
            .count()
    };
    let whole = |index: usize| {
        let count = targets[index].len();
        count > 0 && keyed(index).is_some_and(|key| listed(key) == count)
    };
    for index in 0..table.len() {
        let control = ControlIndex(index as u16);
        let (Some(key), direct) = (keyed(index), controls.targets(control)) else {
            continue;
        };
        if direct.iter().any(|&(m, _)| module(m).enclosure().is_some()) {
            continue;
        }
        let mut reached = Vec::new();
        for (m, inner) in direct {
            module(m).for_each_alias(inner, &mut |_, cells, alias| {
                reached.push((Some(cells as *const ControlCells), alias));
            });
        }
        let rewritten: Vec<&str> = (0..table.len())
            .filter(|&other| other != index && whole(other))
            .filter(|&other| targets[other].iter().all(|target| reached.contains(target)))
            .filter_map(keyed)
            .collect();
        let replaced = replaced_by(keys, key);
        for other in &rewritten {
            assert!(
                replaced.contains(other) || config.get(*other).is_none(),
                "{name}: a write to '{key}' rewrites '{other}', which its config key does not \
                 declare it replaces"
            );
        }
        let exposed = |other: &&&str| (0..table.len()).any(|index| keyed(index) == Some(**other));
        for other in replaced.iter().filter(exposed) {
            assert!(
                rewritten.contains(other),
                "{name}: config key '{key}' declares it replaces '{other}', which a write to it \
                 does not rewrite"
            );
        }
    }
}

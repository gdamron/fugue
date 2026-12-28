//! Planning a reload: the diff between the new document and the running
//! topology, as the runtime mutations that apply it.

use indexmap::IndexMap;
use std::collections::HashSet;

use crate::module_config::{names, replaced_by, ConfigKey, ConfigKind};
use crate::traits::exact_number::json_scalar;
use crate::{ControlValue, Invention};

use super::config_diff::{
    configs_equal, control_updates_for, implicit_restores, stateless_keys, without,
};
use crate::invention::format::ModuleSpec;
use crate::invention::piece_controls::PieceChange;
use crate::invention::shown_controls::ShownControl;
use crate::invention::state::{RuntimeConnectionInfo, RuntimeModuleInfo, WrittenSince};

/// The runtime mutations that turn the current graph into the new document.
#[derive(Debug, Default)]
pub(crate) struct ReloadPlan {
    pub(crate) added: Vec<ModuleSpec>,
    pub(crate) removed: Vec<String>,
    pub(crate) swapped: Vec<ModuleSpec>,
    /// The ids in `swapped` whose change is to the voice count alone (see
    /// [`count_only`]): each is rebuilt at its new count taking over the
    /// running instance's voices and values, when that instance is still
    /// the one planned from.
    pub(crate) carried: Vec<String>,
    /// The ids in `swapped` rebuilt in place, of the same type, by a change
    /// to their definition or to a config key no control takes, other than
    /// those `carried`: each keeps the inner modules the change leaves as
    /// they were, when the running instance is still the one planned from
    /// (see `crate::invention::development::carry::keep_over`).
    pub(crate) kept: Vec<String>,
    pub(crate) control_updates: Vec<(String, String, ControlValue)>,
    /// New configs for modules whose delta lands as control updates, so the
    /// runtime's stored config tracks the document and the next reload does
    /// not re-detect (and re-apply) the same delta.
    pub(crate) refreshed_configs: Vec<(String, serde_json::Value)>,
    /// What a build of each module in `refreshed_configs` sets aside of its
    /// new config, by module id: no live build reports it.
    pub(crate) set_aside: Vec<(String, String)>,
    pub(crate) removed_connections: Vec<RuntimeConnectionInfo>,
    pub(crate) added_connections: Vec<RuntimeConnectionInfo>,
    pub(crate) unchanged: Vec<String>,
    /// The document's entries narrowing a control, within which the modules
    /// in `added` and `swapped` are built.
    pub(crate) ranges: Vec<ShownControl>,
    /// Those whose range it changes on a module that plays on, one without
    /// a range lifting it (see `shown_controls::ranges::changed`).
    pub(crate) narrowed: Vec<ShownControl>,
    /// What it makes of the controls the piece declares of its own, when it
    /// changes them.
    pub(crate) piece: Option<PieceChange>,
}

impl ReloadPlan {
    /// Those of its `ranges` narrowing the controls of module `id`.
    pub(crate) fn ranges_of(&self, id: &str) -> Vec<ShownControl> {
        let named = |entry: &&ShownControl| entry.module == id;
        self.ranges.iter().filter(named).cloned().collect()
    }

    /// Whether control `key` of module `id`, of a type with the config keys
    /// `keys`, goes on from the value it plays: its module plays on or hands
    /// its values over, and no update writes the control or what replaces it.
    pub(super) fn leaves(&self, (id, key): (&str, &str), keys: &[ConfigKey]) -> bool {
        let writes = |(module, written, _): &(String, String, ControlValue)| {
            let replaced = replaced_by(keys, written);
            module == id && (written == key || replaced.iter().any(|gone| names(gone, key)))
        };
        [&self.unchanged, &self.carried]
            .iter()
            .any(|ids| ids.iter().any(|plays_on| plays_on == id))
            && !self.control_updates.iter().any(writes)
    }

    /// Rebuilds from `spec` a module it keeps, whose build then sets what
    /// it writes, stores and warns of.
    pub(super) fn rebuild(&mut self, spec: ModuleSpec) {
        self.unchanged.retain(|id| *id != spec.id);
        self.control_updates.retain(|(id, ..)| *id != spec.id);
        self.refreshed_configs.retain(|(id, _)| *id != spec.id);
        self.set_aside.retain(|(id, _)| *id != spec.id);
        self.narrowed.retain(|entry| entry.module != spec.id);
        self.swapped.push(spec);
    }
}

/// A module type's config keys, and those of them only a reload reads
/// ([`crate::ModuleFactory::reload_keys`]).
pub(crate) type TypeKeys = (&'static [ConfigKey], &'static [&'static str]);

/// What a plan asks about module types and the running modules, whose keys
/// it names by module id.
pub(crate) struct ModuleFacts<'a> {
    pub(crate) config_keys: &'a dyn Fn(&str) -> TypeKeys,
    /// The kind a running module declares a control key as.
    pub(crate) control_kind: &'a dyn Fn(&str, &str) -> Option<ConfigKind>,
    /// Whether a key names one of a running module's event controls.
    pub(crate) is_event: &'a dyn Fn(&str, &str) -> bool,
    /// Whether a running module exposes a control key the plan may write.
    pub(crate) has_control: &'a dyn Fn(&str, &str) -> bool,
    pub(crate) implicit: Option<Implicit<'a>>,
}

/// What a reload restores the controls a new config leaves implicit to.
pub(crate) struct Implicit<'a> {
    /// The authored writes the stored configs do not record.
    pub(crate) written: &'a WrittenSince,
    /// The value control `key` of module `id` has in a fresh build of the
    /// new document, when it has one.
    pub(crate) fresh: &'a dyn Fn(&str, &str) -> Option<ControlValue>,
}

/// Diffs the new document against the current runtime topology.
///
/// A module keeps its running instance (and therefore its phase and state)
/// when its id, type, and config are unchanged and its type's development
/// definition did not change. A config-only change becomes `set_control`
/// updates when every changed top-level key maps to a control the module
/// exposes; otherwise the module is swapped. What counts as a change to a
/// key:
///
/// - Values compare as the kind its module type declares for the key
///   (`config_keys`), or else the running module's control does
///   (`control_kind`), so `440` and `440.0` are no change (see
///   [`ConfigKind::same_value`]).
/// - A key only a reload reads (the second slice `config_keys` gives), or
///   one naming an event control (`is_event`), holds no state in the
///   module: a change to it alone refreshes the stored config, and neither
///   swaps the module nor fires the event (a clock's reset on reload is its
///   own write, [`crate::ModuleFactory::writes_on_reload`]).
///
/// With `implicit`, a kept module's authored writes that its stored config
/// does not record (to a default, an indexed key, a key stored as a null or
/// array) and the new config does not state restore by control writes to
/// the control's value in a fresh build of that config (see
/// [`implicit_restores`]), so the module sounds as the file does without a
/// rebuild. A write `fresh` gives no value for keeps playing
/// (a development instance's, one no write restores). A key the new config
/// removes returns the same way, to its fresh value, and rebuilds the
/// module only when `fresh` gives none. An edit batch passes none: its
/// document states every write it records, and removes no key from a
/// module it keeps.
pub(crate) fn plan_reload(
    current_modules: &IndexMap<String, RuntimeModuleInfo>,
    current_connections: &[RuntimeConnectionInfo],
    new: &Invention,
    changed_types: &HashSet<String>,
    facts: &ModuleFacts<'_>,
) -> Result<ReloadPlan, String> {
    let mut plan = ReloadPlan::default();

    for spec in &new.modules {
        match current_modules.get(&spec.id) {
            None => plan.added.push(spec.clone()),
            Some(info) if info.module_type != spec.module_type => {
                plan.swapped.push(spec.clone());
            }
            Some(_) if changed_types.contains(&spec.module_type) => {
                plan.kept.push(spec.id.clone());
                plan.swapped.push(spec.clone());
            }
            Some(info) => match plan_running(&info.config, spec, facts) {
                Running::Carried => {
                    plan.carried.push(spec.id.clone());
                    plan.swapped.push(spec.clone());
                }
                Running::Rebuilt => {
                    plan.kept.push(spec.id.clone());
                    plan.swapped.push(spec.clone());
                }
                Running::Plays => plan.unchanged.push(spec.id.clone()),
                Running::Updated(updates) => {
                    plan.unchanged.push(spec.id.clone());
                    plan.refreshed_configs
                        .push((spec.id.clone(), spec.config.clone()));
                    let named = |(key, value)| (spec.id.clone(), key, value);
                    plan.control_updates.extend(updates.into_iter().map(named));
                }
            },
        }
    }

    let new_ids: HashSet<&str> = new.modules.iter().map(|spec| spec.id.as_str()).collect();
    plan.removed = current_modules
        .keys()
        .filter(|id| !new_ids.contains(id.as_str()))
        .cloned()
        .collect();

    let desired: Vec<RuntimeConnectionInfo> =
        new.connections
            .iter()
            .map(|conn| {
                Ok(RuntimeConnectionInfo {
                    from: conn.from.clone(),
                    from_port: conn.from_port.clone().ok_or_else(|| {
                        format!("Missing from_port in connection from {}", conn.from)
                    })?,
                    to: conn.to.clone(),
                    to_port: conn
                        .to_port
                        .clone()
                        .ok_or_else(|| format!("Missing to_port in connection to {}", conn.to))?,
                })
            })
            .collect::<Result<_, String>>()?;

    // Connections touching a removed module are cleaned up by remove_module,
    // so only surviving endpoints need explicit disconnects.
    let removed_ids: HashSet<&str> = plan.removed.iter().map(String::as_str).collect();
    plan.removed_connections = current_connections
        .iter()
        .filter(|conn| {
            !desired.contains(conn)
                && !removed_ids.contains(conn.from.as_str())
                && !removed_ids.contains(conn.to.as_str())
        })
        .cloned()
        .collect();
    plan.added_connections = desired
        .into_iter()
        .filter(|conn| !current_connections.contains(conn))
        .collect();

    Ok(plan)
}

/// What a plan does with a running module of the same type and definition.
enum Running {
    /// It plays on: its config builds what is running.
    Plays,
    /// It plays on under its new config, with these control writes.
    Updated(Vec<(String, ControlValue)>),
    /// Rebuilt at another voice count (see [`count_only`]).
    Carried,
    /// Rebuilt by a change no control takes.
    Rebuilt,
}

/// Plans the module running `spec`'s type and definition at the config
/// `previous`.
fn plan_running(
    previous: &serde_json::Value,
    spec: &ModuleSpec,
    facts: &ModuleFacts<'_>,
) -> Running {
    let (keys, reload_only) = (facts.config_keys)(&spec.module_type);
    let is_event = |key: &str| (facts.is_event)(&spec.id, key);
    let has_control = |key: &str| (facts.has_control)(&spec.id, key);
    let kind = |key: &str| {
        let declared = keys.iter().find(|declared| declared.key == key);
        declared
            .map(|declared| declared.kind)
            .or_else(|| (facts.control_kind)(&spec.id, key))
    };
    let fresh = |key: &str| (facts.implicit.as_ref()?.fresh)(&spec.id, key);
    // Keys the running module holds no state for (those only a reload
    // reads, and its events) never rebuild or write it: compared without
    // them, and kept in its config when only they changed.
    let stateless = stateless_keys(reload_only, [previous, &spec.config], is_event);
    let changed = *previous != spec.config;
    let previous = without(previous, &stateless);
    let config = without(&spec.config, &stateless);
    let wholes: Vec<&ConfigKey> = (keys.iter())
        .filter(|declared| !declared.replaces.is_empty() && has_control(declared.key))
        .collect();
    let restore = |key: &str| restore_write(&wholes, &config, key, &fresh);
    let mut updates = if configs_equal(&previous, &config, &kind) {
        (!stateless.is_empty() && changed).then(Vec::new)
    } else {
        match control_updates_for(&previous, &config, &kind, has_control, &restore) {
            Some(updates) => Some(updates),
            None if count_only(&previous, &config, &kind) => return Running::Carried,
            None => return Running::Rebuilt,
        }
    };
    if let Some(implicit) = &facts.implicit {
        // A key the module plays from elsewhere (an agent's prompt from its
        // definition) is restored even where the config states it.
        let unstated = crate::modules::agent::unstated_keys(&spec.module_type, &spec.config);
        let restores = implicit_restores(
            implicit.written.unrecorded(&spec.id),
            &without(&config, unstated),
            updates.as_deref().unwrap_or_default(),
            is_event,
            has_control,
            &restore,
        );
        if !restores.is_empty() {
            updates.get_or_insert_default().extend(restores);
        }
    }
    let Some(mut updates) = updates else {
        return Running::Plays;
    };
    // As a cold build applies the config: a value replacing others (a
    // melody's whole scale) first, then every key it replaces, changed or
    // not (see `ConfigKey::replacing`).
    if !replay_replaced(keys, &config, &mut updates, has_control) {
        return Running::Rebuilt;
    }
    updates.sort_by_key(|(key, _)| replaced_by(keys, key).is_empty());
    Running::Updated(updates)
}

/// Whether `new`, a config of a module of the same type and definition as
/// the one `previous` built, changes the voice count alone: both state
/// `voice_count`, the counts differ, and every other key is the same.
/// Such a change rebuilds the instance at its new count taking over the
/// voices it plays (see `crate::invention::development::carry`); any other
/// rebuilds it fresh.
pub(crate) fn count_only(
    previous: &serde_json::Value,
    new: &serde_json::Value,
    kind: &dyn Fn(&str) -> Option<ConfigKind>,
) -> bool {
    use crate::invention::development::voices::VOICE_COUNT;
    let count = |config: &serde_json::Value| config.get(VOICE_COUNT)?.as_f64();
    let (Some(before), Some(after)) = (count(previous), count(new)) else {
        return false;
    };
    before != after
        && configs_equal(
            &without(previous, &[VOICE_COUNT]),
            &without(new, &[VOICE_COUNT]),
            kind,
        )
}

/// The write that returns control `key` of a kept module to what a fresh
/// build of `config` plays. A key one of the module's `wholes` (its
/// replacing keys that are controls) replaces, a melody's `note_weight.3`
/// under `note_weights`, returns by that whole key, as `config` states it
/// or as built: the positions `config` states are written again after it
/// ([`replay_replaced`]), and nothing the module keeps of a write to the
/// position (a weight a whole scale keeps) outlives the file. Any other
/// key returns as built.
fn restore_write(
    wholes: &[&ConfigKey],
    config: &serde_json::Value,
    key: &str,
    fresh: &dyn Fn(&str) -> Option<ControlValue>,
) -> Option<(String, ControlValue)> {
    let replacing = |declared: &&&ConfigKey| declared.replaces.iter().any(|gone| names(gone, key));
    let Some(whole) = wholes.iter().find(replacing) else {
        return Some((key.to_string(), fresh(key)?));
    };
    // A structured key stated as structure is written as its JSON text; a
    // null reads as absent, as a build reads it.
    let value = match config.get(whole.key).filter(|value| !value.is_null()) {
        Some(value @ (serde_json::Value::Array(_) | serde_json::Value::Object(_)))
            if whole.kind == ConfigKind::Json =>
        {
            ControlValue::String(value.to_string())
        }
        Some(value) => json_scalar(value)?,
        None => fresh(whole.key)?,
    };
    Some((whole.key.to_string(), value))
}

/// Adds to `updates` the keys of `config` an update replaces among the
/// type's `keys`, unchanged as they may be (a melody's count and degrees
/// written within its scale), so they are written again after it, as a
/// cold build of `config` holds them. `false` when one is not a value a
/// control takes, or names no control: only a rebuild plays it as built.
fn replay_replaced(
    keys: &[ConfigKey],
    config: &serde_json::Value,
    updates: &mut Vec<(String, ControlValue)>,
    mut has_control: impl FnMut(&str) -> bool,
) -> bool {
    let mut replayed = Vec::new();
    for (key, _) in updates.iter() {
        for (name, value) in
            crate::invention::authored_document::replaced_in(config, replaced_by(keys, key))
        {
            let pending = |(written, _): &(String, ControlValue)| written == name;
            if updates.iter().any(pending) || replayed.iter().any(pending) {
                continue;
            }
            match json_scalar(value) {
                Some(value) if has_control(name) => replayed.push((name.clone(), value)),
                _ => return false,
            }
        }
    }
    updates.extend(replayed);
    true
}

/// A stored JSON scalar as the f32, flag or text its control reads back,
/// to compare with one; a write carries [`json_scalar`] instead, which
/// keeps the text of a number an f32 misreads.
pub(crate) fn scalar_control_value(value: &serde_json::Value) -> Option<ControlValue> {
    match value {
        serde_json::Value::Number(number) => Some(ControlValue::Number(number.as_f64()? as f32)),
        serde_json::Value::Bool(flag) => Some(ControlValue::Bool(*flag)),
        serde_json::Value::String(text) => Some(ControlValue::String(text.clone())),
        _ => None,
    }
}

//! What a runtime knows of its graph on the control side: its modules,
//! connections, status and the retained document that authored changes are
//! recorded in.

use std::collections::VecDeque;
use std::path::Path;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::invention::format::{Connection, Invention};
use crate::invention::reload::scalar_control_value;
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::shown_controls::{surface_has, ShownControl};
use crate::invention::{audio_assets, authored_document};
use crate::module_config::{names, replaced_by, ConfigKey};
use std::collections::HashMap;

use crate::modules::AudioDiagnosticsSnapshot;
use crate::registry::ReplacingKeys;
use crate::ControlValue;

/// Serializable description of a module in a running invention.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RuntimeModuleInfo {
    /// Stable instance id inside the graph.
    pub id: String,
    /// Registered module type used to build this instance.
    pub module_type: String,
    /// The config the module was built from (assets resolved), plus later
    /// authored control writes to keys it contains and reload control
    /// updates.
    pub config: serde_json::Value,
    /// What the piece calls the module, when it names it (filled in full
    /// snapshots only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Serializable description of a routed connection in a running invention.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RuntimeConnectionInfo {
    /// The module the signal comes from.
    pub from: String,
    /// The output it leaves by.
    pub from_port: String,
    /// The module it goes to.
    pub to: String,
    /// The input it arrives at.
    pub to_port: String,
}

impl RuntimeConnectionInfo {
    /// The connection a document writes as `conn`, an absent port as the
    /// unnamed one.
    pub(crate) fn from_connection(conn: &Connection) -> Self {
        let port = |port: &Option<String>| port.clone().unwrap_or_default();
        Self {
            from: conn.from.clone(),
            from_port: port(&conn.from_port),
            to: conn.to.clone(),
            to_port: port(&conn.to_port),
        }
    }

    /// The connection as a document writes it, an unnamed port left out.
    pub(crate) fn to_connection(&self) -> Connection {
        let named = |port: &String| (!port.is_empty()).then(|| port.clone());
        Connection {
            from: self.from.clone(),
            to: self.to.clone(),
            from_port: named(&self.from_port),
            to_port: named(&self.to_port),
        }
    }
}

/// Lightweight runtime status used by orchestration and external APIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "rpc-schema", derive(schemars::JsonSchema))]
pub struct RuntimeStatus {
    /// Whether a piece is loaded and its stream started; it stays true
    /// while the piece is paused (see [`Self::playing`]).
    pub running: bool,
    /// Whether the loaded piece is paused, held where it stood until it is
    /// resumed. Left out on the wire while false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// Frames per second the graph renders at.
    pub sample_rate: u32,
    /// Modules in the graph, a development instance counting as one.
    pub module_count: usize,
    /// Connections between those modules.
    pub connection_count: usize,
    /// What the audio device reports of its stream; `None` where no device
    /// plays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<AudioDiagnosticsSnapshot>,
    /// Where saving the daemon session stands. Filled in by a daemon; `None`
    /// from the runtime itself, which saves nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<crate::rpc::SessionDurability>,
    /// How the render keeps up with its device, and what it did about it:
    /// voices resting and awake, tails retired, short of time, late
    /// renders. Present whenever a piece is loaded; `None` from the shared
    /// runtime state alone, which renders nothing. Left out on the wire
    /// when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<crate::RenderReport>,
}

impl RuntimeStatus {
    /// Whether the music plays: a piece is running and not paused. What a
    /// status summary reports as `playing`.
    pub fn playing(&self) -> bool {
        self.running && !self.paused
    }
}

/// Authoritative runtime-owned snapshot of modules, connections, and status.
#[derive(Debug, Clone, Default)]
pub struct RuntimeState {
    /// The graph's modules by id, in document order.
    pub modules: IndexMap<String, RuntimeModuleInfo>,
    /// The connections between them.
    pub connections: Vec<RuntimeConnectionInfo>,
    /// Frames per second the graph renders at.
    pub sample_rate: u32,
    /// Whether the piece's stream has started (see
    /// [`RuntimeStatus::running`]).
    pub running: bool,
    /// Whether the piece is paused, as last requested (see
    /// [`RuntimeStatus::paused`]).
    pub paused: bool,
    /// The authored declarative document this graph was built from, kept in
    /// sync with runtime mutations so the live graph can be written back to
    /// disk without losing developments, assets, title, or the
    /// inputs/outputs/controls sections. `None` for graphs assembled without
    /// a document. Module configs stay as authored (`$asset` references
    /// unresolved); connections are mirrored from `connections` on assembly.
    pub document: Option<Invention>,
    /// The lockfile that governed package resolution as this graph's
    /// document was built or last reloaded (see [`crate::pkg::lock`]), set
    /// as the graph commits, a timed reload's as it is adopted. A reload
    /// under another policy rebuilds what may hold package content.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) built_under: crate::pkg::lock::Governance,
    /// The config keys that replace others, per type, as the registry the
    /// graph was built or last reloaded against declares them, for the
    /// writes recorded here (see [`Self::write_stored_control`]).
    pub(crate) replacing: ReplacingKeys,
    /// Which controls load the audio they name, as the same registry
    /// declares them, for the asset writes recorded here (see
    /// [`Self::names_audio`]).
    pub(crate) audio: audio_assets::AudioControls,
    /// The authored writes made to each module since its stored config was
    /// last taken from a document that its stored config tracks apart from
    /// its keys (see [`WrittenSince`]).
    pub(crate) written_since: WrittenSince,
    /// The controls written as performances (see
    /// [`RuntimeSnapshot::performed_values`](super::orchestration::RuntimeSnapshot::performed_values)).
    pub(crate) performed: super::performed::PerformedKeys,
    /// How many authored control writes the document has recorded. A
    /// commit planned from the document before the latest records them
    /// again on top of its own, or, when they are no longer all in
    /// `authored_log`, is refused and planned again (see
    /// `PreparedChange::authored_at`), so the writes it was planned without
    /// are not overwritten.
    pub(crate) authored_epoch: u64,
    pub(crate) authored_log: AuthoredLog,
    /// What building this graph's document set aside without refusing it,
    /// each naming the module it is in (see `load_warnings`).
    pub(crate) load_warnings: Vec<crate::invention::load_warnings::Warning>,
    /// The development definitions as the running piece holds them: as
    /// loaded or last reloaded (a timed reload's as it lands), with every
    /// move made inside one since. Kept here, under the state's own lock on
    /// the control side, so a timed reload adopts them as it lands.
    pub(crate) developments: crate::invention::reload::DevelopmentDefinitions,
}

/// What each module's stored config does not show of the authored writes
/// made to it since the config was last taken from a document (see
/// [`RuntimeState::write_stored_control`]). Forgotten for a module as it is
/// built from a document's config, and for all as a reload adopts one.
#[derive(Debug, Clone, Default)]
pub(crate) struct WrittenSince {
    /// The whole values (keys that replace others) written: within one, a
    /// later write is recorded as the module plays it.
    wholes: HashMap<String, Vec<&'static str>>,
    /// The controls written that the config does not record: a key it
    /// leaves out (a default, an indexed key) or holds as a null, array or
    /// object, or one within a whole value the document holds. A reload
    /// keeping the module restores each the new config does not state as a
    /// scalar to its value in a fresh build of that config.
    unrecorded: HashMap<String, Vec<String>>,
}

impl WrittenSince {
    /// Forgets every module's writes: each config is a document's now.
    pub(crate) fn clear(&mut self) {
        self.wholes.clear();
        self.unrecorded.clear();
    }

    /// Forgets the writes to module `id`, built or removed.
    pub(crate) fn forget(&mut self, id: &str) {
        self.wholes.remove(id);
        self.unrecorded.remove(id);
    }

    /// The controls of `id` written that its stored config does not record.
    pub(crate) fn unrecorded(&self, id: &str) -> &[String] {
        self.unrecorded.get(id).map_or(&[], Vec::as_slice)
    }

    /// Notes a write to `key` of module `id`, whose type declares `keys`,
    /// when it is a whole value. Answers whether `key` lies within a whole
    /// value written before.
    ///
    /// Within a whole value written since the config was taken from a
    /// document, a key is played as that value rewrote it, so it is recorded
    /// whether or not it was stored. Within one the document holds, it is
    /// not: it is noted as unrecorded, as any write to a key the config does
    /// not hold is, and a reload restores it.
    fn write_whole(&mut self, id: &str, keys: &[ConfigKey], key: &str) -> bool {
        let written = self.wholes.get(id).map_or(&[][..], Vec::as_slice);
        let within = keys.iter().any(|whole| {
            written.contains(&whole.key)
                && whole.replaces.iter().any(|replaced| names(replaced, key))
        });
        let whole = (keys.iter()).find(|whole| whole.key == key && !whole.replaces.is_empty());
        if let Some(whole) = whole {
            let written = self.wholes.entry(id.to_string()).or_default();
            if !written.contains(&whole.key) {
                written.push(whole.key);
            }
        }
        within
    }

    fn mark_unrecorded(&mut self, id: &str, key: &str) {
        let keys = self.unrecorded.entry(id.to_string()).or_default();
        if !keys.iter().any(|written| written == key) {
            keys.push(key.to_string());
        }
    }
}

/// The latest authored control writes the document recorded, oldest first.
#[derive(Debug, Clone, Default)]
pub(crate) struct AuthoredLog(VecDeque<(String, String, ControlValue)>);

impl AuthoredLog {
    /// How many it keeps: far more than front doors record while a batch
    /// or reload is planned and built, even one loading samples. Beyond it,
    /// the commit is planned again; each kept write holds its value, a
    /// schedule's text among them. A move of a control of the piece's own
    /// is one for it and one for each setting.
    pub(crate) const CAPACITY: usize = 256;

    fn push(&mut self, write: (String, String, ControlValue)) {
        if self.0.len() == Self::CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(write);
    }

    /// The last `count` recorded, oldest first; `None` when it no longer
    /// keeps them all.
    pub(crate) fn last(&self, count: u64) -> Option<Vec<(String, String, ControlValue)>> {
        let count = usize::try_from(count)
            .ok()
            .filter(|&count| count <= self.0.len())?;
        Some(self.0.iter().skip(self.0.len() - count).cloned().collect())
    }

    /// The last `count` recorded, oldest first, or all it keeps when that
    /// is fewer.
    pub(crate) fn latest(&self, count: u64) -> Vec<(String, String, ControlValue)> {
        let count = usize::try_from(count).map_or(self.0.len(), |count| count.min(self.0.len()));
        self.0.iter().skip(self.0.len() - count).cloned().collect()
    }
}

impl RuntimeState {
    /// What the load reported without refusing, each naming its module.
    pub(crate) fn warning_texts(&self) -> Vec<String> {
        self.load_warnings.iter().map(ToString::to_string).collect()
    }

    /// Builds a summary view suitable for tooling and scripting APIs.
    pub fn status(&self) -> RuntimeStatus {
        RuntimeStatus {
            running: self.running,
            paused: self.paused,
            sample_rate: self.sample_rate,
            module_count: self.modules.len(),
            connection_count: self.connections.len(),
            diagnostics: None,
            session: None,
            render: None,
        }
    }

    /// Records a module added, replaced, or swapped at runtime as `info`,
    /// with the controls of its built `surface`, in the retained document.
    pub(crate) fn document_upsert_module(
        &mut self,
        id: &str,
        info: &RuntimeModuleInfo,
        surface: Option<&ControlSurfaceInstance>,
    ) {
        if let Some(document) = self.document.as_mut() {
            let has = |key: &str| surface.is_some_and(|surface| surface_has(surface, key));
            authored_document::upsert_module(document, id, &info.module_type, &info.config, has);
        }
    }

    /// Records module `id` rebuilt as `info` taking over its running
    /// instance at another voice count: its stored config and document
    /// entry stay as they are, written values included (the instance plays
    /// on with them), but for the voice count `info` plays. The document
    /// entry is left alone when `adopting` (the change's own document is
    /// adopted).
    pub(crate) fn carry_module(&mut self, id: &str, info: &RuntimeModuleInfo, adopting: bool) {
        use crate::invention::development::voices::VOICE_COUNT;
        let count = info.config.get(VOICE_COUNT).cloned();
        let recount = |config: &mut serde_json::Value| {
            if let (Some(config), Some(count)) = (config.as_object_mut(), count.clone()) {
                config.insert(VOICE_COUNT.to_string(), count);
            }
        };
        match self.modules.get_mut(id) {
            Some(running) if running.module_type == info.module_type => {
                recount(&mut running.config)
            }
            _ => {
                self.modules.insert(id.to_string(), info.clone());
            }
        }
        if adopting {
            return;
        }
        let entry = (self.document.as_mut())
            .and_then(|document| document.modules.iter_mut().find(|spec| spec.id == id));
        match entry {
            // Only the voice count changed, which changes no control.
            Some(spec) if spec.module_type == info.module_type => recount(&mut spec.config),
            // Of another type, it keeps none of the shown entries, so its
            // controls are not asked.
            _ => self.document_upsert_module(id, info, None),
        }
    }

    /// The entries of the retained document narrowing the controls of module
    /// `id`, built anew as a `module_type`.
    pub(crate) fn ranges_of(&self, id: &str, module_type: &str) -> Vec<ShownControl> {
        let document = self.document.as_ref();
        document.map_or_else(Vec::new, |document| document.ranges_of(id, module_type))
    }

    /// Removes a module from the retained document.
    pub(crate) fn document_remove_module(&mut self, id: &str) {
        if let Some(document) = self.document.as_mut() {
            authored_document::remove_module(document, id);
        }
    }

    /// Whether the retained document holds `value` for control `key` of
    /// `id`, as a scalar.
    pub(crate) fn holds(&self, id: &str, key: &str, value: &ControlValue) -> bool {
        let held =
            (self.document.as_ref()).and_then(|d| authored_document::held_control(d, id, key));
        held.and_then(|held| scalar_control_value(&held)).as_ref() == Some(value)
    }

    /// Writes a control change into the retained document module's config so
    /// a saved document reproduces the value on a cold rebuild.
    pub(crate) fn document_write_control(&mut self, id: &str, key: &str, value: &ControlValue) {
        let replacing = &self.replacing;
        if let Some(document) = self.document.as_mut() {
            authored_document::write_control(document, id, key, value, |module_type| {
                replacing.config_keys(module_type)
            });
        }
    }

    /// Whether control `key` of module `id` loads the audio it names, as
    /// the module's declaration has it: an `asset` a development exposes
    /// from a frequency does not, and its value is no path.
    pub(crate) fn names_audio(&self, id: &str, key: &str) -> bool {
        match self.modules.get(id) {
            Some(info) => self.audio.names_audio(&info.module_type, key),
            None => audio_assets::is_asset_control(key),
        }
    }

    /// Records an authored control write: in the retained document, and in
    /// the module's stored config when that config already has the key (see
    /// [`Self::write_stored_control`]). A performed write is recorded in
    /// neither.
    ///
    /// Reload plans by diffing the new resolved document against the stored
    /// configs, so a stored config that missed an authored write would make
    /// reloading the original file see no change and keep the written value;
    /// a write it cannot hold is noted apart for reload to restore.
    pub(crate) fn record_authored_control(&mut self, id: &str, key: &str, value: &ControlValue) {
        self.authored_epoch += 1;
        (self.authored_log).push((id.to_string(), key.to_string(), value.clone()));
        // A write the document cannot hold beside the module's config (an
        // agent's prompt over its definition's) plays until a reload
        // restores the config's.
        if (self.modules.get(id)).is_some_and(|info| {
            crate::modules::agent::plays_unrecorded(&info.module_type, &info.config, key)
        }) {
            self.written_since.mark_unrecorded(id, key);
            return;
        }
        if self.record_own_value(id, key, value) {
            return;
        }
        self.document_write_control(id, key, value);
        self.write_stored_control(id, key, value);
    }

    /// [`Self::record_authored_control`] of a write made while the retained
    /// document's file was `origin` (see [`Self::rebased`]).
    pub(crate) fn record_rebased(
        &mut self,
        origin: Option<&Path>,
        (id, key): (&str, &str),
        value: &ControlValue,
    ) {
        let value = self.rebased(origin, (id, key), value);
        self.record_authored_control(id, key, &value);
    }

    /// `value`, written to control `key` of `id` while the retained
    /// document's file was `origin`, as the document records it now: a
    /// relative asset path names the same file (see
    /// [`audio_assets::rebase_asset_write`]).
    pub(crate) fn rebased(
        &self,
        origin: Option<&Path>,
        (id, key): (&str, &str),
        value: &ControlValue,
    ) -> ControlValue {
        let asset = self.names_audio(id, key);
        audio_assets::rebase_asset_write(origin, self.source_path(), asset, value)
    }

    /// Writes back control `key` of `id` after a write to it failed as it
    /// was made, leaving the module playing what it did.
    ///
    /// The document takes back what `before`, the document as it was before
    /// the failing commit, held for the control, or holds nothing for it,
    /// never the module's value, which a performed write may have set. A
    /// relative asset path is rebased from `before`'s directory. The stored
    /// config takes the scalar `before` held, or else the module's `actual`
    /// value, so a later reload diffs against what plays and tries the
    /// write again. Neither is a new authored write, so nothing is logged.
    pub(crate) fn restore_authored_control(
        &mut self,
        before: Option<&Invention>,
        (id, key): (&str, &str),
        actual: &ControlValue,
    ) {
        let held = before.and_then(|before| {
            let held = authored_document::held_control(before, id, key)?;
            let Some(scalar) = scalar_control_value(&held) else {
                return Some(held);
            };
            let from = before.source_path.as_deref();
            let rebased = self.rebased(from, (id, key), &scalar);
            Some(match rebased == scalar {
                true => held,
                false => authored_document::control_json(&rebased),
            })
        });
        let stored = held.as_ref().and_then(scalar_control_value);
        self.write_stored_control(id, key, stored.as_ref().unwrap_or(actual));
        if let Some(document) = self.document.as_mut() {
            authored_document::restore_control(document, id, key, held);
        }
    }

    /// Writes an authored control value into a module's stored config only,
    /// for a caller that records the retained document by other means. Does
    /// nothing when no module has `id`.
    ///
    /// A reload diffs a document against this config, and can express a
    /// change of a scalar it already holds as a control write, but an added
    /// key or a changed null, array or object only by rebuilding the module,
    /// which resets its phase. So only a scalar already stored is
    /// overwritten. Any other write (to a default the file omits, a mixer's
    /// `level.2`, a scheduler's array `schedule`) is noted as unrecorded
    /// ([`WrittenSince`]) for a reload to restore. Two kinds of write are
    /// stored all the same:
    ///
    /// - a sample's `asset.N`, in the entry it names, since a reload must
    ///   rebuild the module to play another sample anyway;
    /// - one replacing other keys (a melody's whole scale, see
    ///   [`ConfigKey::replacing`](crate::module_config::ConfigKey::replacing)),
    ///   which also removes the keys it replaced, and, until the config is
    ///   next taken from a document, a later write to one of those keys:
    ///   the module plays it within that whole value.
    ///
    /// A number the stored one already equals as an `f32` is left as
    /// stored, so writing 440 over `440.0` makes no difference in the JSON.
    /// An asset is stored resolved, as the load resolved it: a reload
    /// compares the file a write names, not its spelling.
    pub(crate) fn write_stored_control(&mut self, id: &str, key: &str, value: &ControlValue) {
        let names_audio = self.names_audio(id, key);
        let write = (key, names_audio);
        let loaded = audio_assets::resolve_checked_asset_write(self.source_path(), write, value);
        let stored = &*audio_assets::stored_asset_write(names_audio, &loaded);
        let Some(info) = self.modules.get_mut(id) else {
            return;
        };
        let keys = self.replacing.config_keys(&info.module_type);
        let within = self.written_since.write_whole(id, keys, key);
        if authored_document::forget_replaced(&mut info.config, replaced_by(keys, key)) || within {
            authored_document::write_config_control(&mut info.config, key, stored);
            return;
        }
        let json = authored_document::control_json(stored);
        if authored_document::write_entry_asset(&mut info.config, key, &json) {
            return;
        }
        let Some(held) = (info.config.as_object_mut())
            .and_then(|config| config.get_mut(key))
            .filter(|held| scalar_control_value(held).is_some())
        else {
            self.written_since.mark_unrecorded(id, key);
            return;
        };
        if let (ControlValue::Number(number), Some(previous)) = (stored, held.as_f64()) {
            if previous as f32 == *number {
                return;
            }
        }
        *held = json;
    }

    /// The file the retained document was loaded from or saved to, if any.
    pub(crate) fn source_path(&self) -> Option<&Path> {
        self.document.as_ref()?.source_path.as_deref()
    }

    /// Assembles the retained declarative document, mirroring the live
    /// graph's connections. Returns `None` when no document was retained.
    pub fn document(&self) -> Option<Invention> {
        let mut document = self.document.clone()?;
        let connections = self.connections.iter();
        document.connections = connections
            .map(RuntimeConnectionInfo::to_connection)
            .collect();
        Some(document)
    }
}

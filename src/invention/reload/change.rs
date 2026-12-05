//! A reload's change, planned on one engine and made on another holding the
//! same graph: what to build, remove and rewire, the control updates, the
//! configs the change refreshes, and the retained document's patch, with
//! the graph it was planned against. Making it reads nothing of the new
//! document but what changed, so its cost follows the size of the change.

use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use super::{ReloadPlan, ReloadReport};
use crate::invention::format::Connection;
use crate::invention::state::{RuntimeConnectionInfo, RuntimeState};
use crate::{ControlValue, Invention, ModuleSpec};

/// A reload made on a render: its report, and its change, for another
/// render holding the same graph to make (see
/// [`RenderEngine::apply_reload`](crate::RenderEngine::apply_reload)).
#[derive(Debug, Clone)]
pub struct Reloaded {
    /// What the reload changed, as the live reload reports it.
    pub report: ReloadReport,
    /// The change it made, for another render to make.
    pub change: ReloadChange,
}

/// A reload's change to a graph, planned against it on one engine (see
/// [`RenderEngine::reload`](crate::RenderEngine::reload)), to make on
/// another holding the same graph (see
/// [`RenderEngine::apply_reload`](crate::RenderEngine::apply_reload)).
/// Its serialized form is for carrying it between the two; its fields are
/// the planning engine's to fill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReloadChange {
    /// The graph it was planned against ([`Topology`]).
    pub(crate) from: Topology,
    /// The modules it adds and those it rebuilds, as built (assets
    /// resolved).
    pub(crate) added: Vec<ModuleSpec>,
    pub(crate) swapped: Vec<ModuleSpec>,
    pub(crate) removed: Vec<String>,
    pub(crate) connections_added: Vec<RuntimeConnectionInfo>,
    pub(crate) connections_removed: Vec<RuntimeConnectionInfo>,
    /// Control writes to the modules it keeps, in order, before checking.
    pub(crate) control_updates: Vec<(String, String, ControlValue)>,
    /// The configs (assets resolved) of the modules it keeps whose change
    /// it makes by control updates.
    pub(crate) refreshed: Vec<(String, serde_json::Value)>,
    /// How many modules it leaves as they are.
    pub(crate) unchanged: usize,
    /// What settling the document set aside, for the report.
    pub(crate) unplaced: Vec<String>,
    /// The document's development definitions changed: the engine making
    /// it loads them from the patched document.
    pub(crate) developments: bool,
    /// The overrides the document's settling dropped, by key.
    pub(crate) dropped: Vec<String>,
    /// The retained document's patch.
    pub(crate) document: DocumentPatch,
}

impl ReloadChange {
    /// `plan`, made against the graph `from`, with the document's `patch`.
    pub(crate) fn of(
        plan: &ReloadPlan,
        from: Topology,
        document: DocumentPatch,
        (developments, dropped, unplaced): (bool, Vec<String>, Vec<String>),
    ) -> Self {
        Self {
            from,
            added: plan.added.clone(),
            swapped: plan.swapped.clone(),
            removed: plan.removed.clone(),
            connections_added: plan.added_connections.clone(),
            connections_removed: plan.removed_connections.clone(),
            control_updates: plan.control_updates.clone(),
            refreshed: plan.refreshed_configs.clone(),
            unchanged: plan.unchanged.len(),
            unplaced,
            developments,
            dropped,
            document,
        }
    }

    /// The plan it makes, taken out of it. Its `unchanged` names no
    /// module: only its count is reported.
    pub(crate) fn take_plan(&mut self) -> ReloadPlan {
        ReloadPlan {
            added: std::mem::take(&mut self.added),
            removed: std::mem::take(&mut self.removed),
            swapped: std::mem::take(&mut self.swapped),
            control_updates: std::mem::take(&mut self.control_updates),
            refreshed_configs: std::mem::take(&mut self.refreshed),
            removed_connections: std::mem::take(&mut self.connections_removed),
            added_connections: std::mem::take(&mut self.connections_added),
            unchanged: Vec::new(),
        }
    }
}

/// A digest of a graph's modules (id and type) and connections, whatever
/// their order: two engines whose digests differ hold different graphs. It
/// reads no config.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Topology(#[serde(with = "hex")] u64);

impl Topology {
    pub(crate) fn of(state: &RuntimeState) -> Self {
        let digest = |item: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            item(&mut hasher);
            hasher.finish()
        };
        let modules = (state.modules.values())
            .map(|info| digest(&|h| (0u8, &info.id, &info.module_type).hash(h)));
        let connections = (state.connections.iter())
            .map(|c| digest(&|h| (1u8, &c.from, &c.from_port, &c.to, &c.to_port).hash(h)));
        // Summed, so the order they are held in does not count.
        Self(modules.chain(connections).fold(0, u64::wrapping_add))
    }
}

/// A `u64` as hexadecimal text, which JSON carries whole.
mod hex {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format!("{value:016x}"))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let text = String::deserialize(deserializer)?;
        u64::from_str_radix(&text, 16).map_err(serde::de::Error::custom)
    }
}

/// What turns one retained document into the next: the modules whose spec
/// is new or changed, those removed, the module order when the patch alone
/// does not give it, the connections when they changed, and every other
/// field when one of them changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DocumentPatch {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    modules: Vec<ModuleSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    order: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connections: Option<Vec<Connection>>,
    /// The document's other fields, its modules and connections empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fields: Option<Box<Invention>>,
    /// The modules whose new spec is the one the change builds them from,
    /// carried once, with the change's (see [`Self::rejoin`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    built: Vec<String>,
}

impl DocumentPatch {
    /// The patch turning `old` into `new`, or `new` whole when there is no
    /// `old`. A new spec that is one of `built`, the specs the change builds
    /// modules from, is named rather than carried.
    pub(crate) fn between(old: Option<&Invention>, new: &Invention, built: &[&ModuleSpec]) -> Self {
        let mut patch = Self::diff(old, new);
        let shared = |spec: &ModuleSpec| built.contains(&spec);
        let (named, carried) = (std::mem::take(&mut patch.modules).into_iter()).partition(shared);
        patch.modules = carried;
        patch.built = named.into_iter().map(|spec: ModuleSpec| spec.id).collect();
        // Rejoined after the specs carried, a new module may land elsewhere
        // than the order the patch implies: the order is then given.
        let held = |id: &String| old.is_some_and(|old| old.modules.iter().any(|s| &s.id == id));
        if patch.order.is_none() && !patch.built.iter().all(held) {
            patch.order = Some(new.modules.iter().map(|spec| spec.id.clone()).collect());
        }
        patch
    }

    /// Carries again the specs it names as built, from `built`.
    pub(crate) fn rejoin<'a>(&mut self, built: impl Iterator<Item = &'a ModuleSpec>) {
        let named = std::mem::take(&mut self.built);
        let specs = built.filter(|spec| named.contains(&spec.id));
        self.modules.extend(specs.cloned());
    }

    fn diff(old: Option<&Invention>, new: &Invention) -> Self {
        let Some(old) = old else {
            return Self {
                modules: new.modules.clone(),
                order: Some(new.modules.iter().map(|spec| spec.id.clone()).collect()),
                connections: Some(new.connections.clone()),
                fields: Some(Box::new(fields_of(new))),
                ..Self::default()
            };
        };
        let held = |id: &str| old.modules.iter().find(|spec| spec.id == id);
        let modules: Vec<ModuleSpec> = (new.modules.iter())
            .filter(|spec| held(&spec.id) != Some(*spec))
            .cloned()
            .collect();
        let removed: Vec<String> = (old.modules.iter())
            .filter(|spec| !new.modules.iter().any(|kept| kept.id == spec.id))
            .map(|spec| spec.id.clone())
            .collect();
        let mut patch = Self {
            modules,
            removed,
            ..Self::default()
        };
        // The order the patch alone leaves: the old one, less what it
        // removes, with what it adds after.
        let mut order: Vec<&str> = (old.modules.iter())
            .map(|spec| spec.id.as_str())
            .filter(|id| !patch.removed.iter().any(|gone| gone == id))
            .collect();
        order.extend(
            (patch.modules.iter())
                .map(|s| s.id.as_str())
                .filter(|id| held(id).is_none()),
        );
        if !order
            .iter()
            .copied()
            .eq(new.modules.iter().map(|spec| spec.id.as_str()))
        {
            patch.order = Some(new.modules.iter().map(|spec| spec.id.clone()).collect());
        }
        if old.connections != new.connections {
            patch.connections = Some(new.connections.clone());
        }
        let fields = fields_of(new);
        if fields_of(old) != fields {
            patch.fields = Some(Box::new(fields));
        }
        patch
    }

    /// Whether it gives a whole document, needing none to patch.
    pub(crate) fn is_whole(&self) -> bool {
        self.order.is_some() && self.connections.is_some() && self.fields.is_some()
    }

    /// The specs `document` holds for the modules it changes, as they are.
    pub(crate) fn held(&self, document: Option<&Invention>) -> Vec<ModuleSpec> {
        let Some(document) = document else {
            return Vec::new();
        };
        let changed = |spec: &&ModuleSpec| self.modules.iter().any(|new| new.id == spec.id);
        document.modules.iter().filter(changed).cloned().collect()
    }

    /// Makes `document` the one it was made toward, keeping its source, or
    /// makes one when there is none and it is whole.
    pub(crate) fn apply(self, document: &mut Option<Invention>) {
        let Self {
            modules,
            removed,
            order,
            connections,
            fields,
            built,
        } = self;
        debug_assert!(built.is_empty(), "rejoined before it is applied");
        let document = match document {
            Some(document) => document,
            None => match &fields {
                Some(fields) => document.insert((**fields).clone()),
                None => return,
            },
        };
        document.modules.retain(|spec| !removed.contains(&spec.id));
        for spec in modules {
            match document.modules.iter_mut().find(|held| held.id == spec.id) {
                Some(held) => *held = spec,
                None => document.modules.push(spec),
            }
        }
        if let Some(order) = order {
            let position = |id: &str| order.iter().position(|named| named == id);
            document.modules.sort_by_key(|spec| position(&spec.id));
        }
        if let Some(connections) = connections {
            document.connections = connections;
        }
        if let Some(fields) = fields {
            let mut fields = *fields;
            fields.modules = std::mem::take(&mut document.modules);
            fields.connections = std::mem::take(&mut document.connections);
            fields.source_path = document.source_path.take();
            *document = fields;
        }
    }
}

/// `document` as it was before a patch replaced the specs `replaced` (see
/// [`DocumentPatch::held`]).
pub(crate) fn before(document: &Invention, replaced: Vec<ModuleSpec>) -> Invention {
    let mut before = document.clone();
    for spec in replaced {
        if let Some(held) = before.modules.iter_mut().find(|held| held.id == spec.id) {
            *held = spec;
        }
    }
    before
}

/// `document` without its modules and connections.
fn fields_of(document: &Invention) -> Invention {
    Invention {
        version: document.version.clone(),
        minimum_core_version: document.minimum_core_version,
        title: document.title.clone(),
        description: document.description.clone(),
        developments: document.developments.clone(),
        assets: document.assets.clone(),
        modules: Vec::new(),
        connections: Vec::new(),
        inputs: document.inputs.clone(),
        outputs: document.outputs.clone(),
        controls: document.controls.clone(),
        layout: document.layout.clone(),
        main_clock: document.main_clock.clone(),
        source_path: None,
    }
}

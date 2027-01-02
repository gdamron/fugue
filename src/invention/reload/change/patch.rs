//! What turns one retained document into the next, carried with a reload's
//! change so the engine making it patches its document in place rather
//! than reading the new one whole.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use crate::invention::format::Connection;
use crate::{ControlValue, Invention, ModuleSpec};

/// The modules whose spec is new or changed (a spec the change builds a
/// module from named rather than carried again), those removed, the new
/// modules' order, the module order whenever the rest does not give it, the
/// wires removed and added (or every connection, when that does not give
/// their order), and every other field when one of them changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct DocumentPatch {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    modules: Vec<ModuleSpec>,
    /// The modules whose new spec is the one the change builds them from,
    /// carried once, with the change's (see [`Self::rejoin`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    built: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    removed: Vec<String>,
    /// The new modules, in the order they follow the modules kept.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    added: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    order: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wires_removed: Vec<Connection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    wires_added: Vec<Connection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connections: Option<Vec<Connection>>,
    /// The document's other fields, its modules and connections empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fields: Option<Box<Invention>>,
    /// The file the document was read from, when that changed: null when it
    /// was read from none.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "stated"
    )]
    source: Option<Option<PathBuf>>,
}

/// Reads a stated path, null included: serde reads a null as an absent one.
fn stated<'de, D: Deserializer<'de>>(path: D) -> Result<Option<Option<PathBuf>>, D::Error> {
    Option::deserialize(path).map(Some)
}

impl DocumentPatch {
    /// The patch turning `old` into `new`, or `new` whole when there is no
    /// `old`. A new spec that is one of `built`, the specs the change builds
    /// modules from, is named rather than carried.
    pub(crate) fn between(old: Option<&Invention>, new: &Invention, built: &[&ModuleSpec]) -> Self {
        let ids = |document: &Invention| document.modules.iter().map(|s| s.id.clone()).collect();
        let Some(old) = old else {
            return Self {
                modules: new.modules.clone(),
                added: ids(new),
                order: Some(ids(new)),
                connections: Some(new.connections.clone()),
                fields: Some(Box::new(fields_of(new))),
                source: Some(new.source_path.clone()),
                ..Self::default()
            };
        };
        let held: HashMap<&str, &ModuleSpec> = (old.modules.iter())
            .map(|spec| (spec.id.as_str(), spec))
            .collect();
        let kept: HashSet<&str> = new.modules.iter().map(|spec| spec.id.as_str()).collect();
        let changed = (new.modules.iter()).filter(|spec| held.get(spec.id.as_str()) != Some(spec));
        let is_built = |spec: &ModuleSpec| built.contains(&spec);
        let (named, modules): (Vec<&ModuleSpec>, Vec<&ModuleSpec>) =
            changed.partition(|s| is_built(s));
        let added: Vec<String> = (new.modules.iter())
            .filter(|spec| !held.contains_key(spec.id.as_str()))
            .map(|spec| spec.id.clone())
            .collect();
        let mut patch = Self {
            modules: modules.into_iter().cloned().collect(),
            built: named.into_iter().map(|spec| spec.id.clone()).collect(),
            removed: (old.modules.iter().map(|spec| &spec.id))
                .filter(|id| !kept.contains(id.as_str()))
                .cloned()
                .collect(),
            ..Self::default()
        };
        // The order the patch alone leaves: the modules kept, as they were,
        // then the new ones.
        let left = (old.modules.iter())
            .map(|spec| spec.id.as_str())
            .filter(|id| kept.contains(id));
        let left = left.chain(added.iter().map(String::as_str));
        if !left.eq(new.modules.iter().map(|spec| spec.id.as_str())) {
            patch.order = Some(ids(new));
        }
        patch.added = added;
        if old.connections != new.connections {
            let wires_removed = missing(&old.connections, &new.connections);
            let wires_added = missing(&new.connections, &old.connections);
            let left = (old.connections.iter())
                .filter(|wire| !wires_removed.contains(wire))
                .chain(&wires_added);
            if left.eq(new.connections.iter()) {
                (patch.wires_removed, patch.wires_added) = (wires_removed, wires_added);
            } else {
                patch.connections = Some(new.connections.clone());
            }
        }
        let fields = fields_of(new);
        if fields_of(old) != fields {
            patch.fields = Some(Box::new(fields));
        }
        if old.source_path != new.source_path {
            patch.source = Some(new.source_path.clone());
        }
        patch
    }

    /// Carries again the specs it names as built, from `built`.
    pub(crate) fn rejoin<'a>(&mut self, built: impl Iterator<Item = &'a ModuleSpec>) {
        let named = std::mem::take(&mut self.built);
        let specs = built.filter(|spec| named.contains(&spec.id));
        self.modules.extend(specs.cloned());
    }

    /// Whether it gives a whole document, needing none to patch.
    pub(crate) fn is_whole(&self) -> bool {
        self.order.is_some() && self.connections.is_some() && self.fields.is_some()
    }

    /// The specs `document` holds for the modules it changes that
    /// `updates` writes, as they are: what a write that fails keeps (see
    /// [`before`]).
    pub(crate) fn held(
        &self,
        document: Option<&Invention>,
        updates: &[(String, String, ControlValue)],
    ) -> Vec<ModuleSpec> {
        let Some(document) = document else {
            return Vec::new();
        };
        let changes =
            |id: &String| self.modules.iter().any(|spec| &spec.id == id) || self.built.contains(id);
        let written = |id: &String| updates.iter().any(|(module_id, ..)| module_id == id);
        (document.modules.iter())
            .filter(|spec| written(&spec.id) && changes(&spec.id))
            .cloned()
            .collect()
    }

    /// Makes `document` the one it was made toward, or makes one when
    /// there is none and it is whole. A new module already in `document`
    /// (as an edit's commit places one) takes its place in the patch's
    /// order.
    pub(crate) fn apply(self, document: &mut Option<Invention>) {
        let Self {
            modules,
            built,
            removed,
            added,
            order,
            wires_removed,
            wires_added,
            connections,
            fields,
            source,
        } = self;
        debug_assert!(built.is_empty(), "rejoined before it is applied");
        let document = match document {
            Some(document) => document,
            None => match &fields {
                Some(fields) => document.insert((**fields).clone()),
                None => return,
            },
        };
        let rank: Option<HashMap<&str, usize>> = (order.as_ref()).map(|order| {
            order
                .iter()
                .enumerate()
                .map(|(i, id)| (id.as_str(), i))
                .collect()
        });
        let gone = |id: &String| {
            removed.contains(id)
                || added.contains(id)
                || rank
                    .as_ref()
                    .is_some_and(|rank| !rank.contains_key(id.as_str()))
        };
        document.modules.retain(|spec| !gone(&spec.id));
        // What only this document placed of a module removed goes with it.
        // Its shown controls need no forgetting: the list is one of the
        // fields, so a list that differs is replaced by the new document's,
        // which its build checked names no module it lacks, and one that
        // does not already names none (no edit adds an entry).
        for id in &removed {
            document.layout.modules.remove(id);
            document.main_clock.take_if(|clock| clock == id);
        }
        let mut new = HashMap::new();
        for spec in modules {
            if added.contains(&spec.id) {
                new.insert(spec.id.clone(), spec);
            } else if let Some(held) = document.modules.iter_mut().find(|h| h.id == spec.id) {
                *held = spec;
            }
        }
        document
            .modules
            .extend(added.iter().filter_map(|id| new.remove(id)));
        if let Some(rank) = &rank {
            document
                .modules
                .sort_by_key(|spec| rank.get(spec.id.as_str()).copied());
        }
        match connections {
            Some(connections) => document.connections = connections,
            None => {
                let wires = &mut document.connections;
                wires.retain(|wire| !wires_removed.contains(wire));
                wires.extend(wires_added);
            }
        }
        if let Some(fields) = fields {
            let mut fields = *fields;
            fields.modules = std::mem::take(&mut document.modules);
            fields.connections = std::mem::take(&mut document.connections);
            fields.source_path = document.source_path.take();
            *document = fields;
        }
        if let Some(source) = source {
            document.source_path = source;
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

/// The items of `from` that `other` lacks.
fn missing<T: PartialEq + Clone>(from: &[T], other: &[T]) -> Vec<T> {
    from.iter()
        .filter(|item| !other.contains(item))
        .cloned()
        .collect()
}

/// `document` without its modules, connections and source.
fn fields_of(document: &Invention) -> Invention {
    Invention {
        version: document.version.clone(),
        minimum_core_version: document.minimum_core_version,
        title: document.title.clone(),
        description: document.description.clone(),
        keywords: document.keywords.clone(),
        developments: document.developments.clone(),
        assets: document.assets.clone(),
        modules: Vec::new(),
        connections: Vec::new(),
        inputs: document.inputs.clone(),
        outputs: document.outputs.clone(),
        controls: document.controls.clone(),
        layout: document.layout.clone(),
        main_clock: document.main_clock.clone(),
        shown_controls: document.shown_controls.clone(),
        directions: document.directions.clone(),
        picture: document.picture.clone(),
        source_path: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn document(source: Option<&str>) -> Invention {
        let json = r#"{
            "version": "1.0.0",
            "title": "Two",
            "modules": [
                { "id": "osc", "type": "oscillator", "config": { "frequency": 220.0 } },
                { "id": "dac", "type": "dac" }
            ],
            "connections": [
                { "from": "osc", "from_port": "audio", "to": "dac", "to_port": "audio" }
            ]
        }"#;
        let mut document = Invention::from_json(json).unwrap();
        document.source_path = source.map(PathBuf::from);
        document
    }

    /// `patch` as another engine reads it.
    fn sent(patch: DocumentPatch) -> DocumentPatch {
        serde_json::from_str(&serde_json::to_string(&patch).unwrap()).unwrap()
    }

    #[test]
    fn a_sent_patch_clears_sets_or_leaves_the_source_path() {
        for (old, new) in [
            (Some("a.json"), None),
            (None, Some("b.json")),
            (Some("a.json"), Some("b.json")),
            (Some("a.json"), Some("a.json")),
        ] {
            let new = document(new);
            let mut patched = Some(document(old));
            sent(DocumentPatch::between(patched.as_ref(), &new, &[])).apply(&mut patched);
            assert_eq!(patched, Some(new));
        }
    }

    #[test]
    fn a_whole_document_is_made_from_nothing_or_over_another() {
        let new = document(Some("b.json"));
        let mut other = document(None);
        other.modules.remove(0);
        other.connections.clear();
        for mut patched in [None, Some(other)] {
            let patch = sent(DocumentPatch::between(None, &new, &[]));
            assert!(patch.is_whole());
            patch.apply(&mut patched);
            assert_eq!(patched.as_ref(), Some(&new));
        }
    }

    /// Oscillators `modules` and a dac, each wired to it as `wires` lists.
    fn oscillators(modules: &[&str], wires: &[&str]) -> Invention {
        let modules = modules
            .iter()
            .map(|id| json!({ "id": id, "type": "oscillator" }));
        let dac = json!({ "id": "dac", "type": "dac" });
        let wires = wires.iter().map(
            |from| json!({ "from": from, "from_port": "audio", "to": "dac", "to_port": "audio" }),
        );
        let document = json!({
            "version": "1.0.0",
            "modules": modules.chain([dac]).collect::<Vec<_>>(),
            "connections": wires.collect::<Vec<_>>()
        });
        Invention::from_json(&document.to_string()).unwrap()
    }

    /// Each edit, sent and applied, makes the new document, and names an
    /// order or carries the connections whole only when it has to.
    #[test]
    fn a_sent_patch_keeps_the_order_of_modules_and_wires() {
        let old = oscillators(&["a", "b", "c"], &["a", "b", "c"]);
        for (modules, wires, orders, rewires) in [
            // A wire or a module removed, or wires added after those kept.
            (&["a", "b", "c"][..], &["a", "c"][..], false, false),
            (&["a", "c"], &["a", "c"], false, false),
            (&["a", "b", "c"], &["a", "c", "b"], false, true),
            // Modules reordered.
            (&["c", "a", "b"], &["a", "b", "c"], true, false),
            // A module added between two others, and its wire too.
            (
                &["a", "new", "b", "c"],
                &["a", "b", "c", "new"],
                true,
                false,
            ),
            (&["a", "new", "b", "c"], &["a", "new", "b", "c"], true, true),
            // One gone, one new, the rest reordered.
            (&["c", "new", "a"], &["new", "c"], true, true),
        ] {
            let new = oscillators(modules, wires);
            let patch = sent(DocumentPatch::between(Some(&old), &new, &[]));
            assert_eq!(patch.order.is_some(), orders, "{modules:?}");
            assert_eq!(patch.connections.is_some(), rewires, "{wires:?}");
            let mut patched = Some(old.clone());
            patch.apply(&mut patched);
            assert_eq!(patched, Some(new));
        }
    }
}

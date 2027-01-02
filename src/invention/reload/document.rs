//! A reload's new document, checked and planned against the graph an
//! engine holds, by the same steps for the live runtime and for an offline
//! render: validation by a throwaway build of the whole document, then the
//! plan ([`plan_reload`]) from the graph's state and
//! control surfaces.

use indexmap::IndexMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use super::config_diff;
use super::{
    changed_development_types, plan_reload, DevelopmentDefinitions, Implicit, ModuleFacts,
    ReloadError, ReloadPlan,
};
use crate::control_request::Writer;
use crate::invention::builder::{resolve_invention_assets, InventionBuilder};
use crate::invention::load_warnings;
use crate::invention::piece_controls::{start_of, PieceChange};
use crate::invention::runtime::ControlSurfaceInstance;
use crate::invention::shown_controls::ranges;
use crate::invention::state::RuntimeState;
use crate::module_config::ConfigKind;
use crate::{Invention, ModuleRegistry};

/// A new document that passed validation, with what the engine adopts if
/// the reload commits.
pub(crate) struct ValidatedDocument {
    /// The document as authored (assets unresolved), to retain.
    pub(crate) document: Invention,
    /// The document with assets resolved, to diff.
    pub(crate) resolved: Invention,
    /// The registry with the document's development factories registered.
    pub(crate) registry: Arc<ModuleRegistry>,
    /// The document's development definitions as loaded.
    pub(crate) definitions: DevelopmentDefinitions,
    /// The control surfaces of the validation build, by module id: what a
    /// fresh build of the document starts each control at, for a reload to
    /// restore what the document leaves implicit (see [`Implicit`]).
    pub(crate) fresh: Arc<Mutex<IndexMap<String, ControlSurfaceInstance>>>,
    /// The layout entries, main clock and names the document's settling
    /// dropped (see [`Invention::settle_presentation`]), for the reload's
    /// report.
    pub(crate) unplaced: Vec<String>,
    /// What the validation build set aside of each module's config, by
    /// module id.
    set_aside: Vec<(String, String)>,
}

/// Validates `invention` for a reload of a graph at `sample_rate` built
/// from `base`, the pristine registry, by a throwaway build of the whole
/// document, so a development removed from the document is an error
/// exactly as on a cold load. The build is in validation mode, so nothing
/// it builds activates an output: a recorder that is already running is
/// not built again over the file it is writing. Changes nothing.
pub(crate) fn validate(
    mut invention: Invention,
    sample_rate: u32,
    base: &ModuleRegistry,
) -> Result<ValidatedDocument, ReloadError> {
    // The retained document drops a layout entry placing no module of
    // it, a module this reload removes included, a main clock naming
    // none of its clocks, and a name that cannot name a module.
    let mut unplaced = invention.settle_presentation();
    let mut document = invention.clone();
    let invalid = |error: Box<dyn std::error::Error>| ReloadError::Invalid(error.to_string());
    let (resolved, loaded) = resolve_invention_assets(invention, None, None).map_err(invalid)?;
    // And an override that no longer places a module of a development
    // it borrows: one the new package version no longer has, say.
    let (definitions, overridden) =
        DevelopmentDefinitions::of(loaded.clone()).settling(&mut document);
    unplaced.extend(overridden);

    // The built runtime is discarded but for its control surfaces and what
    // it set aside, which the reload's report says rather than stderr.
    let builder = InventionBuilder::with_registry(sample_rate, base.for_validation())
        .with_loaded(loaded.clone())
        .reporting_checks();
    let (built, _) = load_warnings::collected(|| builder.build(resolved.clone()));
    let (built, _) = built.map_err(invalid)?;
    let fresh = built.control_surfaces.clone();
    let set_aside = (built.state.lock().unwrap().load_warnings.iter())
        .filter_map(|warning| Some((warning.modules.first()?.clone(), warning.to_string())))
        .collect();
    drop(built);
    // What the reload adopts: the document's development factories,
    // registered live from the same loaded definitions.
    let registry: ModuleRegistry = InventionBuilder::with_registry(sample_rate, base.clone())
        .with_loaded(loaded)
        .register_developments_only(&resolved)
        .map_err(invalid)?;

    Ok(ValidatedDocument {
        document,
        resolved,
        registry: Arc::new(registry),
        definitions,
        fresh,
        unplaced,
        set_aside,
    })
}

/// The graph a reload is planned against, as its engine holds it: its
/// state and the control surfaces of its modules.
pub(crate) struct Running<'a> {
    pub(crate) state: &'a Mutex<RuntimeState>,
    pub(crate) surfaces: &'a Mutex<IndexMap<String, ControlSurfaceInstance>>,
    /// Whether a module built under another package lock than the one
    /// governing now is rebuilt (see `governed`): on the live engine,
    /// which adopts the lock with the reload. A render builds as an edit
    /// batch builds there, under no lock of its own.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) governed: bool,
}

impl Running<'_> {
    /// The config kind a reload reads `key` of `module_id` as, when the
    /// running module declares it as a control.
    fn control_kind(&self, module_id: &str, key: &str) -> Option<ConfigKind> {
        let surfaces = self.surfaces.lock().unwrap();
        let declaration = surfaces.get(module_id)?.declaration(key)?;
        Some(declaration.decl.kind.config_kind())
    }

    /// Whether `key` of `module_id` is one of the running module's event
    /// controls, which fire rather than hold a value.
    fn is_event_control(&self, module_id: &str, key: &str) -> bool {
        let surfaces = self.surfaces.lock().unwrap();
        (surfaces
            .get(module_id)
            .and_then(|surface| surface.declaration(key)))
        .is_some_and(|declared| declared.decl.event)
    }

    /// Whether a reload can write `key` of `module_id` as a control: one
    /// the module reads back and clients write. A read-only control (a
    /// mixer's `channel_count`) changes only as its module is rebuilt.
    fn reload_writes(&self, module_id: &str, key: &str) -> bool {
        let surfaces = self.surfaces.lock().unwrap();
        let Some(surface) = surfaces.get(module_id) else {
            return false;
        };
        // A control read only as its module is built takes a rebuild.
        let read_only = (surface.declaration(key)).is_some_and(|declared| {
            declared.decl.writer == Writer::Telemetry || declared.decl.read_at_build
        });
        surface.get_control(key).is_ok() && !read_only && !surface.refuses_writes(key)
    }
}

/// Diffs a validated document against `running`'s topology.
pub(crate) fn plan(
    running: &Running<'_>,
    validated: &ValidatedDocument,
) -> Result<ReloadPlan, ReloadError> {
    // The modules, the definitions and the lock they were built under,
    // read together.
    let state = running.state.lock().unwrap();
    let changed_types = changed_development_types(&state.developments, &validated.definitions);
    let (current_modules, current_connections) = (state.modules.clone(), state.connections.clone());
    let written = state.written_since.clone();
    let shown_now = (state.document.as_ref()).map(|document| document.shown_controls.clone());
    let declares = (state.document.as_ref()).map_or_else(PieceChange::default, PieceChange::of);
    #[cfg(not(target_arch = "wasm32"))]
    let built_under = state.built_under.clone();
    drop(state);
    // A development instance is not restored: its config is applied as
    // it binds, after a validation build reads it, and one key may set
    // several inner controls to different values.
    let developments: HashSet<&str> = (validated.resolved.modules.iter())
        .filter(|spec| {
            validated
                .definitions
                .loaded
                .get(&spec.module_type)
                .is_some()
        })
        .map(|spec| spec.id.as_str())
        .collect();
    let fresh = |module_id: &str, key: &str| {
        if developments.contains(module_id) {
            return None;
        }
        let surfaces = validated.fresh.lock().unwrap();
        config_diff::fresh_value(surfaces.get(module_id)?.as_ref(), key)
    };
    let mut plan = plan_reload(
        &current_modules,
        &current_connections,
        &validated.resolved,
        &changed_types,
        &ModuleFacts {
            config_keys: &|module_type| {
                let registry = &validated.registry;
                let keys = registry.config_keys(module_type);
                (keys, registry.reload_keys(module_type))
            },
            control_kind: &|module_id, key| running.control_kind(module_id, key),
            is_event: &|module_id, key| running.is_event_control(module_id, key),
            has_control: &|module_id, key| running.reload_writes(module_id, key),
            implicit: Some(Implicit {
                written: &written,
                fresh: &fresh,
            }),
        },
    )
    .map_err(ReloadError::Invalid)?;
    #[cfg(not(target_arch = "wasm32"))]
    if running.governed {
        super::governed::rebuild_under_another_policy(&mut plan, validated, &built_under);
    }
    let shown = &validated.resolved.shown_controls;
    plan.ranges = (shown.iter())
        .filter(|entry| entry.range.is_some())
        .cloned()
        .collect();
    let plays_on = [&plan.unchanged, &plan.carried, &plan.kept];
    let shown_now = shown_now.unwrap_or_default();
    // One of the piece's own that starts anew where its first setting puts
    // it: as that plays, when it plays on, else as the document builds it.
    plan.piece = PieceChange::between(&declares, PieceChange::of(&validated.resolved), |entry| {
        let first = entry.moves.as_ref()?.first()?;
        let mut specs = validated.resolved.modules.iter();
        let spec = specs.find(|spec| spec.id == first.module)?;
        let keys = validated.registry.config_keys(&spec.module_type);
        let plays_on = plan.leaves((&first.module, &first.control), keys);
        let surfaces = match plays_on {
            true => running.surfaces,
            false => &*validated.fresh,
        };
        let start = start_of(entry, &surfaces.lock().unwrap());
        Some((start, plays_on && entry.value.is_none()))
    });
    plan.narrowed = ranges::changed(&shown_now, shown)
        .filter(|entry| plays_on.iter().any(|ids| ids.contains(&entry.module)))
        .collect();
    // A build reports what it set aside; a module kept with a new config or
    // range gets none but the validation build's.
    let changed = |id: &String| {
        let running = current_modules.get(id).map(|info| &info.config);
        (plan.narrowed.iter()).any(|entry| entry.module == *id)
            || (plan.refreshed_configs.iter())
                .any(|(refreshed, config)| refreshed == id && running != Some(config))
    };
    plan.set_aside = (validated.set_aside.iter())
        .filter(|(id, _)| changed(id))
        .cloned()
        .collect();
    // A kept module's reload writes (a clock that resets on reload)
    // land after its config's, so they act on the new values. Only a
    // reload makes them: an edit batch keeps the clock's position, and
    // a module inside a development is not reached (its spec is the
    // development's).
    for spec in &validated.resolved.modules {
        if !plan.unchanged.contains(&spec.id) {
            continue;
        }
        let writes = validated
            .registry
            .writes_on_reload(&spec.module_type, &spec.config);
        plan.control_updates.extend(
            writes
                .into_iter()
                .map(|(key, value)| (spec.id.clone(), key.to_string(), value)),
        );
    }
    Ok(plan)
}

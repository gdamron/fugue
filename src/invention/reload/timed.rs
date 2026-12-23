//! A reload timed: the document validated, planned and prepared now, as an
//! untimed reload is, then queued to land on a sample or a beat, its config
//! changes to modules it keeps chained to the landing (see
//! `publish::timed_chain`).

use std::sync::{Arc, Mutex};

use indexmap::IndexMap;

use super::commit::{adopt_configs, PreparedCommit};
use super::{ReloadError, ReloadPlan, RELOAD_ATTEMPTS};
use crate::control_request::RequestId;
use crate::invention::declared::DeclaredSurface;
use crate::invention::format::ModuleSpec;
use crate::invention::layout::InlineLayouts;
use crate::invention::names::PresentationChanges;
use crate::invention::publish::EditTime;
use crate::invention::reload::DevelopmentDefinitions;
use crate::invention::runtime::timed::edit_time;
use crate::invention::runtime::{ControlSurfaceInstance, GraphCommandError, RunningInvention};
use crate::invention::state::RuntimeState;
use crate::rpc::{EditWhen, RequestStatus};
use crate::Invention;

/// Why a timed reload that changes a development's definition is refused.
pub(crate) const TIMED_DEFINITIONS: &str = "A timed reload cannot change a development's \
     definition yet: reload untimed, or keep the definitions as they are";

impl RunningInvention {
    /// [`Self::reload`], landing `when` rather than at once, unless
    /// `ttl_ms` milliseconds pass first. Returns the queued request's
    /// status. A beat time counts on the clock it names, otherwise on the
    /// invention's first clock.
    ///
    /// Refused as an untimed reload is, and also, with nothing queued, when
    /// the document changes a development's definition (reload it untimed),
    /// changes no structure (time a control write instead), changes a
    /// control of a module it keeps that cannot be timed (an undeclared
    /// control), adds or removes a code or agent module, or names a time
    /// that can never come.
    ///
    /// Its config changes to modules it keeps (a clock's reset included)
    /// play from the sample it lands on. A module it keeps whose change no
    /// condition can time (a payload, such as a melody's whole scale, or a
    /// key removed from an undeclared module) is rebuilt as it lands
    /// instead. Its document is retained once it
    /// is adopted, with any authored write made meanwhile to a module it
    /// keeps and a control it does not change, and with the layout as it
    /// then stands, the reload's own placements made on top. While it waits, any other
    /// structural edit, reload or edit batch cancels it, as does an
    /// authored write to a module it rebuilds or removes.
    pub fn reload_at(
        &mut self,
        invention: Invention,
        when: &EditWhen,
        ttl_ms: Option<u64>,
    ) -> Result<RequestStatus, ReloadError> {
        let time = edit_time(when, None).map_err(ReloadError::Apply)?;
        let ttl = self.ttl_samples(ttl_ms);
        let validated = self.validate_document(invention)?;
        // A timed reload builds with the registry running, so its
        // definitions must build what the running ones do; they are adopted
        // (presentation and all) as it lands. A new registry is not yet.
        if validated.definitions.loaded != self.definitions().loaded {
            return Err(ReloadError::Invalid(TIMED_DEFINITIONS.to_string()));
        }
        let mut attempt = 1;
        loop {
            let base = self.live.generation();
            let authored = self.live.authored_epoch();
            let mut plan = self.plan_document(&validated)?;
            let running = Unchained {
                state: &self.state,
                control_surfaces: &self.control_surfaces,
            };
            running.rebuild_unchained(&mut plan, &validated.resolved);
            let set_aside = plan.set_aside.clone();
            let document = Some(validated.document.clone());
            // What the reload changes of the layout and names as they stand
            // now, made again on them as they stand when it lands.
            let (retained, _) = self.live.document_with_epoch();
            let presentation = PresentationChanges::between(retained.as_ref(), &validated.document);
            let inline = retained
                .as_ref()
                .map(Invention::inline_layouts)
                .unwrap_or_default();
            let landing = Landing {
                presentation,
                inline,
                before: self.definitions(),
                loaded: validated.definitions.clone(),
            };
            let queued = self
                .prepare_plan(base, plan, document, None)
                .map(|prepared| prepared.planned_at(authored))
                .and_then(|prepared| self.queue_reload(prepared, landing, time, ttl));
            match queued {
                Ok(id) => {
                    // A request's status has nowhere to carry warnings.
                    let set_aside = set_aside.iter().map(|(_, warning)| warning);
                    for warning in validated.unplaced.iter().chain(set_aside) {
                        eprintln!("Warning: {warning}");
                    }
                    return Ok(self.status_of(id));
                }
                Err(GraphCommandError::TopologyMoved) if attempt < RELOAD_ATTEMPTS => attempt += 1,
                Err(error) => return Err(ReloadError::Apply(error)),
            }
        }
    }
}

/// What a timed reload's plan is checked against: the running state and
/// control surfaces, a running invention's or a render's.
pub(crate) struct Unchained<'a> {
    pub(crate) state: &'a Mutex<RuntimeState>,
    pub(crate) control_surfaces: &'a Mutex<IndexMap<String, ControlSurfaceInstance>>,
}

impl Unchained<'_> {
    /// Rebuilds, rather than writes as it lands, a module `plan` keeps
    /// whose write no condition can chain to the landing: a payload (a
    /// melody's whole scale), or a key the document removes from a module
    /// whose controls are outside the request queue. Its new spec, built
    /// now, plays that key as a fresh build does from the sample the
    /// reload lands on.
    pub(crate) fn rebuild_unchained(&self, plan: &mut ReloadPlan, document: &Invention) {
        let stated = |config: &serde_json::Value, key: &str| config.get(key).is_some();
        let removed: Vec<(String, String)> = {
            let state = self.state.lock().unwrap();
            (plan.control_updates.iter())
                .filter(|(id, key, _)| {
                    let spec = document.modules.iter().find(|spec| spec.id == *id);
                    let was = state
                        .modules
                        .get(id)
                        .is_some_and(|info| stated(&info.config, key));
                    was && spec.is_some_and(|spec| !stated(&spec.config, key))
                })
                .map(|(id, key, _)| (id.clone(), key.clone()))
                .collect()
        };
        let rebuilt: Vec<ModuleSpec> = {
            let surfaces = self.control_surfaces.lock().unwrap();
            let unchained = |module_id: &str, key: &str| {
                let declared = (surfaces.get(module_id))
                    .and_then(|surface| surface.as_any())
                    .and_then(|any| any.downcast_ref::<DeclaredSurface>());
                match declared {
                    Some(declared) => declared.is_payload(key),
                    None => (removed.iter()).any(|(id, gone)| id == module_id && gone == key),
                }
            };
            (document.modules.iter())
                .filter(|spec| {
                    (plan.control_updates.iter())
                        .any(|(id, key, _)| *id == spec.id && unchained(id, key))
                })
                .cloned()
                .collect()
        };
        for spec in rebuilt {
            plan.control_updates.retain(|(id, _, _)| *id != spec.id);
            plan.refreshed_configs.retain(|(id, _)| *id != spec.id);
            plan.set_aside.retain(|(id, _)| *id != spec.id);
            plan.unchanged.retain(|id| *id != spec.id);
            plan.swapped.push(spec);
        }
    }
}

/// What a timed reload puts on the document as it stands when it lands.
struct Landing {
    /// What it changes of the layout and names.
    presentation: PresentationChanges,
    /// The inline developments' layouts it was made against, which say
    /// which modules inside them it moves.
    inline: InlineLayouts,
    /// Its development definitions, and those it was made against.
    loaded: DevelopmentDefinitions,
    before: DevelopmentDefinitions,
}

impl RunningInvention {
    /// Queues `prepared`, whose document, as it lands, takes the layout and
    /// names the retained document then has with the reload's own made on
    /// top (see [`Landing`]): a module moved or named while it waits, and
    /// not moved or named by the reload, keeps where it was moved and what
    /// it was called, and so does a module moved inside an inline
    /// development. Its development definitions are adopted as it lands, an
    /// arrangement made meanwhile kept the same way.
    fn queue_reload(
        &self,
        prepared: PreparedCommit,
        landing: Landing,
        time: EditTime<'_>,
        ttl: Option<u64>,
    ) -> Result<RequestId, GraphCommandError> {
        let PreparedCommit {
            change,
            document,
            control_updates,
            refreshed_configs,
            #[cfg(not(target_arch = "wasm32"))]
            built_under,
            ..
        } = prepared;
        let Landing {
            presentation,
            inline,
            before,
            loaded,
        } = landing;
        let retain = move |state: &mut RuntimeState| {
            adopt_configs(state, document.is_some(), refreshed_configs);
            if let Some(mut document) = document {
                if let Some(current) = &state.document {
                    document.carry_presentation(current, &presentation);
                    document.carry_development_layouts(current, Some(&inline));
                }
                // Its definitions, as an untimed reload adopts them (the
                // builds they make are the ones running: the reload was
                // refused otherwise), each arrangement made meanwhile kept,
                // and an override made meanwhile that they no longer place
                // dropped too.
                let landed = (**loaded.loaded()).clone();
                let landed = landed.landing(before.loaded(), state.developments.loaded());
                let landed = loaded.with_loaded(Arc::new(landed));
                state.developments = landed.settled_again(&mut document);
                state.document = Some(document);
            }
            // The graph is built under the reload's lock once it lands.
            #[cfg(not(target_arch = "wasm32"))]
            {
                state.built_under = built_under;
            }
        };
        let registry = self.registry();
        let built_with = Some(&registry);
        (self.live).commit_built_when(change, built_with, time, ttl, retain, &control_updates)
    }
}

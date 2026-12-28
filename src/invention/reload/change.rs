//! A reload's change, planned on one engine and made on another holding the
//! same graph: what to build, remove and rewire, the control updates, the
//! configs the change refreshes, and the retained document's patch, with
//! what it was planned against. Making it reads nothing of the new
//! document but what changed.

mod digest;
mod patch;

use serde::{Deserialize, Serialize};

pub(crate) use digest::Digest;
pub(crate) use patch::{before, DocumentPatch};

use super::{ReloadPlan, ReloadReport};
use crate::invention::layout::InlineLayouts;
use crate::invention::names::PresentationChanges;
use crate::invention::piece_controls::PieceChange;
use crate::invention::shown_controls::ShownControl;
use crate::invention::state::RuntimeConnectionInfo;
use crate::{ControlValue, ModuleSpec};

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
    /// The graph it was planned against ([`Digest::topology`]).
    pub(crate) from: Digest,
    /// The modules it adds and those it rebuilds, as built (assets
    /// resolved).
    pub(crate) added: Vec<ModuleSpec>,
    pub(crate) swapped: Vec<ModuleSpec>,
    /// The ids in `swapped` whose change is to the voice count alone,
    /// which take over the instance they replace (see
    /// [`count_only`](super::count_only)).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) carried: Vec<String>,
    /// The ids in `swapped` that keep the inner modules the change leaves
    /// as they were (see [`ReloadPlan::kept`](super::ReloadPlan)).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) kept: Vec<String>,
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
    /// What settling the document set aside, and the new configs of modules
    /// it keeps, for the report.
    pub(crate) unplaced: Vec<String>,
    /// The document's development definitions changed: the engine making
    /// it loads them from the patched document.
    pub(crate) developments: bool,
    /// The overrides the document's settling dropped, by key.
    pub(crate) dropped: Vec<String>,
    /// The retained document's patch.
    pub(crate) document: DocumentPatch,
    /// The document's entries narrowing a control, and those whose range it
    /// changes on a module that plays on (see [`ReloadPlan`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) ranges: Vec<ShownControl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) narrowed: Vec<ShownControl>,
    /// What it makes of the controls the piece declares of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) piece: Option<PieceChange>,
    /// What a timed reload changes of the layout and names, and the inline
    /// developments' layouts it was planned against, to make again on the
    /// document as it stands when it lands (see
    /// [`RenderEngine::plan_reload`](crate::RenderEngine::plan_reload)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) presentation: Option<Box<(PresentationChanges, InlineLayouts)>>,
}

impl ReloadChange {
    /// `plan`, made against the graph `from`, with the document's patch.
    pub(crate) fn of(
        plan: &ReloadPlan,
        from: Digest,
        document: DocumentPatch,
        (developments, dropped, mut unplaced): (bool, Vec<String>, Vec<String>),
    ) -> Self {
        unplaced.extend(plan.set_aside.iter().map(|(_, warning)| warning.clone()));
        Self {
            from,
            added: plan.added.clone(),
            swapped: plan.swapped.clone(),
            carried: plan.carried.clone(),
            kept: plan.kept.clone(),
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
            ranges: plan.ranges.clone(),
            narrowed: plan.narrowed.clone(),
            piece: plan.piece.clone(),
            presentation: None,
        }
    }

    /// The plan it makes, taken out of it. Its `unchanged` names no
    /// module: only its count is reported.
    pub(crate) fn take_plan(&mut self) -> ReloadPlan {
        ReloadPlan {
            added: std::mem::take(&mut self.added),
            removed: std::mem::take(&mut self.removed),
            swapped: std::mem::take(&mut self.swapped),
            carried: std::mem::take(&mut self.carried),
            kept: std::mem::take(&mut self.kept),
            control_updates: std::mem::take(&mut self.control_updates),
            refreshed_configs: std::mem::take(&mut self.refreshed),
            set_aside: Vec::new(),
            removed_connections: std::mem::take(&mut self.connections_removed),
            added_connections: std::mem::take(&mut self.connections_added),
            unchanged: Vec::new(),
            ranges: std::mem::take(&mut self.ranges),
            narrowed: std::mem::take(&mut self.narrowed),
            piece: self.piece.take(),
        }
    }
}

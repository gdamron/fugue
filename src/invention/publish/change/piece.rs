//! The controls a piece declares of its own, as a change leaves them (see
//! `invention::piece_controls`).
//!
//! A change that adopts a document takes what it declares
//! ([`GraphChange::declare`]). Any other keeps what plays, less each setting
//! whose module it leaves without the control, as the retained document
//! does. Every change finds the settings again on the graph it leaves,
//! whose modules may have moved or been rebuilt.

use std::sync::Arc;

use indexmap::IndexMap;

use super::{BuiltModule, GraphChange, MirrorModule, TopologyMirror};
use crate::invention::directions::changes;
use crate::invention::piece_controls::{PieceChange, PieceControls, PieceDeclared};
use crate::invention::publish::timed_chain::lists;
use crate::invention::publish::timed_status::Touched;
use crate::invention::runtime::{GraphCommandError, ModuleInstance};
use crate::invention::shown_controls::moves::{refuse_unmovable, PIECE};
use crate::invention::shown_controls::surface_has;
use crate::invention::state::RuntimeModuleInfo;
use crate::GraphModule;

impl GraphChange {
    /// Has the piece declare what `piece` does once the change commits.
    pub(crate) fn declare(&mut self, piece: PieceChange) {
        self.declaring = Some(piece);
    }

    /// Settles what the piece declares of its own on the graph the change
    /// leaves (see the module docs), once its edits are made. Refuses a
    /// change that leaves a control unable to move one of its settings, a
    /// direction unable to make one of its changes, or a module where those
    /// controls are reached.
    pub(super) fn settle_piece(&mut self) -> Result<(), GraphCommandError> {
        let running = self.piece.clone();
        let (declared, changes) = match (&self.declaring, &running) {
            (Some(declaring), _) => (declaring.clone(), true),
            (None, Some(running)) if !self.rescheduling.touched.is_empty() => {
                let has = |module: &str, control: &str| {
                    let surface = self.surfaces.get(module);
                    surface.is_some_and(|surface| surface_has(surface, control))
                };
                let mut kept = running.kept(has);
                if !self.mirror.modules.values().any(|module| module.is_clock) {
                    kept.directions
                        .iter_mut()
                        .for_each(|each| each.over_beats = None);
                }
                let changes = !running.declares(&kept);
                (kept, changes)
            }
            _ => return Ok(()),
        };
        let has_module = |id: &str| self.contains(id);
        for entry in &declared.controls {
            refuse_unmovable(&declared.controls, entry, &has_module, &self.surfaces)
                .map_err(GraphCommandError::ControlError)?;
        }
        let lists = (&*declared.controls, &*declared.directions);
        for direction in &declared.directions {
            let named = format!("direction '{}'", direction.control);
            changes::refuse(&named, direction, lists, &has_module, &self.surfaces)
                .map_err(GraphCommandError::ControlError)?;
        }
        if !changes {
            return Ok(());
        }
        if declared.is_empty() {
            if self.piece.take().is_some() && !self.contains(PIECE) {
                self.mirror.remove(PIECE);
                self.surfaces.shift_remove(PIECE);
                self.edits += 1;
            }
            return Ok(());
        }
        let running = running.as_deref();
        let (settled, arriving) = PieceDeclared::changed(running, &declared, &self.surfaces);
        let settled = Arc::new(settled);
        self.arriving = arriving;
        self.piece = Some(settled.clone());
        let shares = running.is_some_and(|running| running.shares(&settled));
        match self.mirror.modules.get_mut(PIECE).filter(|_| shares) {
            Some(module) => {
                module.piece = Some(settled);
                self.edits += 1;
            }
            None => self.upsert(PIECE, built(&settled)),
        }
        Ok(())
    }

    /// Where the piece's own controls play on the graph the change leaves:
    /// put in place of what it built for them, or returned, to take over
    /// from where they play now.
    pub(super) fn place_piece(&mut self) -> Option<ModuleInstance> {
        let declared = self.mirror.modules.get(PIECE)?.piece.clone()?;
        let index_of = |id: &str| self.mirror.modules.get_index_of(id);
        let arriving = std::mem::take(&mut self.arriving);
        let placed = PieceControls::on(&declared, index_of, &self.surfaces).arriving(arriving);
        let placed = GraphModule::Module(Box::new(placed));
        match self.built.get_mut(PIECE) {
            Some(built) => {
                built.instance = Some(placed);
                None
            }
            None => Some(placed),
        }
    }
}

/// What a timed edit leaves and builds, and declares of the piece's own
/// controls.
pub(in crate::invention::publish) type Leaves<'a> = (
    &'a TopologyMirror,
    &'a IndexMap<String, BuiltModule>,
    Option<&'a PieceChange>,
);

/// What a timed edit does to a write to the control `key` of `own`, the
/// piece's own as they play: undoes it when it drops the control or starts
/// it anew, and when it removes, rebuilds or writes (`chained`) a setting
/// the write moves.
pub(in crate::invention::publish) fn own_touched(
    (own, key): (&PieceDeclared, &str),
    (left, built, declares): Leaves<'_>,
    chained: &[(String, String)],
) -> Option<Touched> {
    if declares.is_some_and(|declares| declares.unsets(key)) {
        return Some(Touched::Written);
    }
    own.moves(key).find_map(|setting| {
        let setting = (&*setting.module, &*setting.control);
        let written = lists(chained, setting).then_some(Touched::Written);
        written.or_else(|| left.touched(built, setting))
    })
}

/// A module built to play `declared`, placed as the change compiles (see
/// [`GraphChange::place_piece`]).
fn built(declared: &Arc<PieceDeclared>) -> BuiltModule {
    let nowhere = PieceControls::on(declared, |_| None, &Default::default());
    let instance = GraphModule::Module(Box::new(nowhere));
    BuiltModule {
        module: MirrorModule::of(&instance),
        instance: Some(instance),
        info: RuntimeModuleInfo {
            id: PIECE.to_string(),
            module_type: PIECE.to_string(),
            config: serde_json::Value::Null,
            name: None,
        },
        surface: Some(declared.surface()),
        handles: Vec::new(),
        writes: Vec::new(),
        ranges: Vec::new(),
        warnings: Vec::new(),
        carried: false,
        kept: false,
    }
}

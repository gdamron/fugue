//! The controls a piece declares of its own, as they play: each keeps its
//! own value, and a write to it moves every setting its declaration names
//! (see [`shown_controls::moves`](super::shown_controls::moves)).
//!
//! They live on one module of the graph, [`PieceControls`], which has no
//! ports, makes no sound and is listed nowhere as a module; its surface is
//! in the directory as [`PIECE`], so everything that reads or writes a
//! control reaches them as it does any other. Applying a write to one, the
//! graph moves its settings at the same sample (`SignalGraph::move_settings`).
//!
//! A setting is found by its place in the graph, so each change to the graph
//! takes a new [`PieceControls`] resolved against what the change leaves. It
//! shares the running one's cells, so no value moves and nothing is copied.
//!
//! Loading moves nothing: a control starts where its declaration says, or
//! where its first setting's own value puts it, and every setting starts at
//! its own.

use std::borrow::Cow;
use std::sync::Arc;

use super::format::ControlRange;
use super::publish::SurfaceMap;
use super::runtime::ControlSurfaceInstance;
use super::shown_controls::moves::PIECE;
use super::shown_controls::{ControlMove, ShownControl};
use crate::control_request::{
    Automation, ControlCells, ControlDecl, ControlIndex, ControlTable, DeclKind, MapScale, Refusal,
    RtValue, TargetMap, Writer,
};
use crate::invention::declared::DeclaredSurface;
use crate::Module;

/// What a piece declares of its own controls, and the cells holding where
/// each stands.
pub(crate) struct PieceDeclared {
    entries: Vec<ShownControl>,
    table: ControlTable,
    cells: Arc<ControlCells>,
}

impl std::fmt::Debug for PieceDeclared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(&self.entries).finish()
    }
}

/// The map `entry` moves `setting` by.
pub(crate) fn map_of(entry: &ShownControl, setting: &ControlMove) -> TargetMap {
    let ControlRange { min, max } = setting.target_range;
    TargetMap::new(
        entry.own_range(),
        (min as f32, max as f32),
        MapScale::Linear,
    )
}

/// Where `entry` stands as its piece loads (see the module docs), its
/// settings read from `surfaces`.
fn start_of(entry: &ShownControl, surfaces: &SurfaceMap) -> f32 {
    let (min, max) = entry.own_range();
    let first = || {
        let setting = entry.moves.as_ref()?.first()?;
        let stands = (surfaces.get(&setting.module)?).read_number(&setting.control)?;
        Some(map_of(entry, setting).inverse(stands))
    };
    let written = entry.value.map(|value| value as f32);
    written.or_else(first).unwrap_or(min).max(min).min(max)
}

impl PieceDeclared {
    /// What `shown` declares, if anything, starting beside the modules
    /// `surfaces` reads. The list has been checked (see
    /// `Invention::refuse_unreadable_shown`).
    pub(crate) fn of(shown: &[ShownControl], surfaces: &SurfaceMap) -> Option<Arc<Self>> {
        let entries: Vec<_> = (shown.iter())
            .filter(|entry| entry.is_own())
            .cloned()
            .collect();
        let decls = entries.iter().map(|entry| {
            let ((min, max), start) = (entry.own_range(), start_of(entry, surfaces));
            ControlDecl {
                key: Cow::Owned(entry.control.clone()),
                writer: Writer::Requests,
                ..ControlDecl::new(
                    "",
                    DeclKind::Number { min, max },
                    RtValue::F32(start),
                    "Moves several of the piece's settings at once",
                )
                .clamped(min, max)
            }
        });
        if entries.is_empty() {
            return None;
        }
        let table = ControlTable::built(decls.collect()).expect("a checked list");
        let cells = Arc::new(ControlCells::new(table.defaults()));
        Some(Arc::new(Self {
            entries,
            table,
            cells,
        }))
    }

    /// The surface its controls are reached through.
    pub(crate) fn surface(&self) -> ControlSurfaceInstance {
        let cells = self.cells.clone();
        Arc::new(DeclaredSurface::new(self.table.clone(), cells))
    }
}

/// A setting one of the piece's own controls moves, found on one graph.
struct Setting {
    module: usize,
    control: ControlIndex,
    map: TargetMap,
    /// Its cells and those of every control it reaches, whose holds a write
    /// that moves it is weighed against and takes.
    reached: Automation,
}

/// Where a write to one of the piece's own controls puts one of its
/// settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Moved {
    pub(crate) module: usize,
    pub(crate) control: ControlIndex,
    pub(crate) value: RtValue,
}

/// The module of a graph the piece's own controls are on (see the module
/// docs).
pub(crate) struct PieceControls {
    declared: Arc<PieceDeclared>,
    /// The settings each control moves, in the order declared.
    settings: Vec<Vec<Setting>>,
}

impl PieceControls {
    /// `declared` on the graph whose modules are in the order `index_of`
    /// gives and whose controls `surfaces` reads. A setting not found there
    /// is not moved.
    pub(crate) fn on(
        declared: &Arc<PieceDeclared>,
        index_of: impl Fn(&str) -> Option<usize>,
        surfaces: &SurfaceMap,
    ) -> Self {
        let find = |entry: &ShownControl, setting: &ControlMove| {
            let reached = (surfaces.get(&setting.module)?).automation(&setting.control)?;
            Some(Setting {
                module: index_of(&setting.module)?,
                control: reached.index,
                map: map_of(entry, setting),
                reached,
            })
        };
        let settings = (declared.entries.iter())
            .map(|entry| {
                let moves = entry.moves.iter().flatten();
                moves.filter_map(|setting| find(entry, setting)).collect()
            })
            .collect();
        Self {
            declared: declared.clone(),
            settings,
        }
    }

    pub(crate) fn declared(&self) -> &Arc<PieceDeclared> {
        &self.declared
    }

    /// Where `control`, as it stands, puts the setting at `position` of
    /// those it moves. Allocation-, free- and lock-free.
    pub(crate) fn moved(&self, control: ControlIndex, position: usize) -> Option<Moved> {
        let setting = (self.settings.get(usize::from(control.0))?).get(position)?;
        let RtValue::F32(value) = self.declared.cells.load(control)? else {
            return None;
        };
        Some(Moved {
            module: setting.module,
            control: setting.control,
            value: RtValue::F32(setting.map.forward(value)),
        })
    }
}

/// Calls `f` with the control `reached` writes and those it reaches in turn.
/// None is an event, all `f` reads `table` for.
fn walk(
    reached: &Automation,
    table: &ControlTable,
    f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex),
) {
    f(table, &reached.cells, reached.index);
    for alias in reached.aliases.iter().flat_map(|aliases| aliases.iter()) {
        walk(alias, table, f);
    }
}

impl Module for PieceControls {
    fn name(&self) -> &str {
        PIECE
    }

    fn process(&mut self, _frames: usize) -> bool {
        true
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &[]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut []
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &[]
    }

    fn set_input(&mut self, port: &str, _value: f32) -> Result<(), String> {
        Err(format!("Unknown input port: {port}"))
    }

    fn get_output(&self, port: &str) -> Result<f32, String> {
        Err(format!("Unknown output port: {port}"))
    }

    #[allow(private_interfaces)]
    fn piece_controls(&self) -> Option<&PieceControls> {
        Some(self)
    }

    /// It holds nothing its cells do not, which it shares with the one it
    /// replaces.
    fn take_over(&mut self, previous: &mut dyn Module) -> bool {
        (previous.piece_controls())
            .is_some_and(|previous| Arc::ptr_eq(&self.declared.cells, &previous.declared.cells))
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&self.declared.table, &self.declared.cells))
    }

    /// Holds the value: moving the settings is the graph's.
    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        let range = (self.declared.table.decl(control)).and_then(|(decl, _)| decl.clamp);
        match (value, range) {
            (RtValue::F32(value), Some((min, max))) => Ok(RtValue::F32(value.max(min).min(max))),
            _ => Err(Refusal::Unsupported),
        }
    }

    #[allow(private_interfaces)]
    fn for_each_alias(
        &self,
        control: ControlIndex,
        f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex),
    ) {
        for setting in self
            .settings
            .get(usize::from(control.0))
            .into_iter()
            .flatten()
        {
            walk(&setting.reached, &self.declared.table, f);
        }
    }
}

#[cfg(test)]
#[path = "piece_controls_tests.rs"]
mod tests;

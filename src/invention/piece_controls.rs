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
//! Beside them, each of the piece's [directions](super::directions) that has
//! changes is an event control of the same module, and firing it changes its
//! settings at the same sample (see [`firing`]).
//!
//! Loading moves nothing: a control starts where its declaration says, or
//! where its first setting's own value puts it, and every setting starts at
//! its own.

use std::borrow::Cow;
use std::sync::Arc;

use super::directions::Direction;
use super::format::{ControlRange, Invention};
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

mod change;
mod firing;
mod record;
pub(crate) use change::Arriving;
pub use change::PieceChange;
pub(crate) use firing::Change;
use firing::Firing;
pub(crate) use record::{own_control, OwnMove};

/// What a piece declares of its own controls, and the cells holding where
/// each stands.
pub(crate) struct PieceDeclared {
    entries: Vec<ShownControl>,
    /// The directions with changes, whose controls follow the entries'.
    directions: Vec<Direction>,
    /// The clock their beats are counted on, when the piece names one.
    main_clock: Option<String>,
    /// Where the random numbers they draw start, when they draw any.
    seed: Option<u64>,
    table: ControlTable,
    cells: Arc<ControlCells>,
}

impl std::fmt::Debug for PieceDeclared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (f.debug_list().entries(&self.entries))
            .entries(&self.directions)
            .finish()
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

/// `value` held within the range the control `entry` declares runs over.
fn within(entry: &ShownControl, value: f32) -> f32 {
    let (min, max) = entry.own_range();
    value.max(min).min(max)
}

/// Where `entry` stands as its piece loads (see the module docs), its
/// settings read from `surfaces`.
pub(crate) fn start_of(entry: &ShownControl, surfaces: &SurfaceMap) -> f32 {
    let first = || {
        let setting = entry.moves.as_ref()?.first()?;
        let stands = (surfaces.get(&setting.module)?).read_number(&setting.control)?;
        Some(map_of(entry, setting).inverse(stands))
    };
    let written = entry.value.map(|value| value as f32);
    let start = written.or_else(first);
    within(entry, start.unwrap_or(f32::NEG_INFINITY))
}

impl PieceDeclared {
    /// What `document` declares, if anything, starting beside the modules
    /// `surfaces` reads. Its lists have been checked (see
    /// `Invention::refuse_unreadable_shown` and
    /// `Invention::refuse_unreadable_directions`).
    pub(crate) fn of(document: &Invention, surfaces: &SurfaceMap) -> Option<Arc<Self>> {
        let declares = PieceChange::of(document);
        let start = |entry: &ShownControl| start_of(entry, surfaces);
        (!declares.is_empty()).then(|| Arc::new(Self::starting(&declares, surfaces, start)))
    }

    /// What `change` declares, on cells of their own, each control starting
    /// where `start` says.
    fn starting(
        change: &PieceChange,
        surfaces: &SurfaceMap,
        start: impl Fn(&ShownControl) -> f32,
    ) -> Self {
        let controls = change.controls.iter().map(|entry| {
            let (min, max) = entry.own_range();
            let start = within(entry, start(entry));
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
        let directions = change.directions.iter().map(|direction| ControlDecl {
            key: Cow::Owned(direction.control.clone()),
            writer: Writer::Requests,
            only_while_playing: firing::only_while_playing(direction, surfaces),
            ..ControlDecl::new(
                "",
                DeclKind::Bool,
                RtValue::Bool(false),
                "Trigger: a true write takes the piece in this direction",
            )
            .event()
        });
        let table = ControlTable::built(controls.chain(directions).collect());
        let table = table.expect("checked lists");
        let cells = Arc::new(ControlCells::new(table.defaults()));
        Self::declaring(change, table, cells)
    }

    /// What `change` declares, on `cells` laid out by `table`.
    fn declaring(change: &PieceChange, table: ControlTable, cells: Arc<ControlCells>) -> Self {
        Self {
            entries: change.controls.clone(),
            seed: firing::seed(&change.directions),
            directions: change.directions.clone(),
            main_clock: change.main_clock.clone(),
            table,
            cells,
        }
    }

    /// The most settings its directions can have gliding at once.
    pub(crate) fn most_glides(&self) -> usize {
        firing::most_glides(&self.entries, &self.directions)
    }

    /// `value` held within the range `control` runs over.
    fn within(&self, control: ControlIndex, value: f32) -> f32 {
        let range = (self.table.decl(control)).and_then(|(decl, _)| decl.clamp);
        range.map_or(value, |(min, max)| value.max(min).min(max))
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
    /// What its directions change.
    firing: Firing,
    main_clock: Option<usize>,
    arriving: Arriving,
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
        let settings: Vec<Vec<Setting>> = (declared.entries.iter())
            .map(|entry| {
                let moves = entry.moves.iter().flatten();
                moves.filter_map(|setting| find(entry, setting)).collect()
            })
            .collect();
        let moved = |own: ControlIndex| {
            let settings = settings.get(usize::from(own.0)).into_iter().flatten();
            settings.map(|setting| setting.module).collect()
        };
        Self {
            declared: declared.clone(),
            firing: Firing::on(declared, &index_of, surfaces, moved),
            main_clock: declared.main_clock.as_deref().and_then(&index_of),
            settings,
            arriving: Arriving::default(),
        }
    }

    /// It, its controls coming to stand as `arriving` says once it takes
    /// over from where they play.
    pub(crate) fn arriving(self, arriving: Arriving) -> Self {
        Self { arriving, ..self }
    }

    pub(crate) fn declared(&self) -> &Arc<PieceDeclared> {
        &self.declared
    }

    /// Starts each control its change starts anew, once the graph it is on
    /// is installed. Allocation- and lock-free.
    pub(crate) fn start(&self) {
        for &(control, start, playing) in &self.arriving.starts {
            let playing = playing.then(|| self.first_puts(control)).flatten();
            let start = RtValue::F32(playing.unwrap_or(start));
            self.declared.cells.publish(control, start);
        }
    }

    /// Where the first setting of `control`, as it stands, puts it: for one
    /// of a development's, as the inner control it reaches stands, whichever
    /// key or schedule last moved that.
    fn first_puts(&self, control: ControlIndex) -> Option<f32> {
        let first = self.settings.get(usize::from(control.0))?.first()?;
        let stands = first.reached.current()?;
        Some(first.map.inverse(stands))
    }

    /// Where the control that was `was` before the change that brought
    /// these is among them; `None` when the change dropped it. Allocation-
    /// and lock-free.
    pub(crate) fn follow(&self, was: ControlIndex) -> Option<ControlIndex> {
        self.arriving.follow(was)
    }

    /// Where `control`, as it stands, puts the setting at `position` of
    /// those it moves. Allocation-, free- and lock-free.
    pub(crate) fn moved(&self, control: ControlIndex, position: usize) -> Option<Moved> {
        let RtValue::F32(value) = self.declared.cells.load(control)? else {
            return None;
        };
        self.moved_by(control, value, position)
    }

    /// Where `control` standing at `value` would put the setting at
    /// `position` of those it moves. Allocation-, free- and lock-free.
    pub(crate) fn moved_by(
        &self,
        control: ControlIndex,
        value: f32,
        position: usize,
    ) -> Option<Moved> {
        let setting = (self.settings.get(usize::from(control.0))?).get(position)?;
        Some(Moved {
            module: setting.module,
            control: setting.control,
            value: RtValue::F32(setting.map.forward(value)),
        })
    }
}

/// What [`walk`] reads a reached control in: none is an event, all a table
/// is read for there, and the piece's own table declares others by its index.
static UNDECLARED: ControlTable = ControlTable::of(&[]);

/// Calls `f` with the control `reached` writes and those it reaches in turn.
fn walk(reached: &Automation, f: &mut dyn FnMut(&ControlTable, &ControlCells, ControlIndex)) {
    f(&UNDECLARED, &reached.cells, reached.index);
    for alias in reached.aliases.iter().flat_map(|aliases| aliases.iter()) {
        walk(alias, f);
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

    #[allow(private_interfaces)]
    fn piece_controls_mut(&mut self) -> Option<&mut PieceControls> {
        Some(self)
    }

    /// It holds nothing its cells do not, which it shares with the one it
    /// replaces unless the change makes them other controls, but how far its
    /// directions have drawn. What waited for a control follows it (see
    /// [`Self::follow`]).
    fn take_over(&mut self, previous: &mut dyn Module) -> bool {
        let Some(previous) = previous.piece_controls() else {
            return false;
        };
        let cells = &previous.declared.cells;
        self.arriving.take_over(&self.declared, cells);
        self.draw_on(previous);
        true
    }

    #[allow(private_interfaces)]
    fn declared(&self) -> Option<(&ControlTable, &ControlCells)> {
        Some((&self.declared.table, &self.declared.cells))
    }

    /// Holds the value, or notes the direction fired: moving the settings is
    /// the graph's.
    #[allow(private_interfaces)]
    fn apply(&mut self, control: ControlIndex, value: RtValue) -> Result<RtValue, Refusal> {
        if let Some(pressed) = self.press(control, value) {
            return Ok(pressed);
        }
        match value {
            RtValue::F32(value) => Ok(RtValue::F32(self.declared.within(control, value))),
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
            walk(&setting.reached, f);
        }
    }
}

#[cfg(test)]
#[path = "piece_controls_tests.rs"]
mod tests;

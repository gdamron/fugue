//! Tables played on rising edges: a cursor over a module's [`BeatTable`]
//! whose clock input carries something other than one clock's gate (a
//! sequencer's gate, an LFO, a mix of signals). Its module counts the
//! input's rising edges, as it does inside a development; the drain counts
//! them too, from the same inputs, and writes each entry just before its
//! target computes the sample of its step's edge, splitting the target's
//! segment there as a condition's request does (see
//! `crate::invention::graph::conditions`).
//!
//! # Steps
//!
//! An edge is the clock input rising past [`GATE_LEVEL`]. Step 0 is the
//! first edge since the module started, or since its reset input last rose:
//! that restarts the table, ending its ramps. Another plan plays on from
//! the step counted: entries at or before it have had their edge, and the
//! old plan's ramps end.
//!
//! # Where entries land
//!
//! On the edge's sample, for a target computing after every module feeding
//! the clock and reset inputs (one acyclic and not a sink): after the
//! requests, conditions and clock tables' entries due there. Any other
//! target (a sink, a feedback group's member, one computing before a source)
//! takes them at the end of the segment, late.
//!
//! # Ramps
//!
//! Measured in edges (see [`ramps`]). An entry on a control ends the
//! table's ramp there, and the drain's ramps in beats.

pub(super) use self::ramps::EdgeRamps;
use super::tables::{Playing, Tables};
use super::BeatHost;
use crate::control_request::condition::GATE_LEVEL;
use crate::control_request::hold::FrameScope;
use crate::control_request::ramps::Ramps;
use crate::control_request::table::{BeatTable, Counted};

mod ramps;

/// The targets a cursor remembers: a table writing more modules is looked
/// at for every module.
const TARGETS: usize = 8;

/// What edge cursors need of the graph, on top of [`BeatHost`].
pub(crate) trait EdgeHost: BeatHost {
    /// The current segment's first sample and length.
    fn segment(&self) -> (u64, usize);

    /// Input `port` of module `module` at frame `frame` of the segment:
    /// every route into it summed, as the module reads it (0 for none).
    fn input(&self, module: usize, port: Option<usize>, frame: usize) -> f32;

    /// Whether `target` is split on the segment's edges of `module`: an
    /// acyclic module, not a sink, computing after every module feeding
    /// `ports`.
    fn splits(&self, module: usize, ports: Ports, target: usize) -> bool;

    /// The installed index of the module named `id`.
    fn module_index(&self, id: &str) -> Option<usize>;
}

/// A table's module's clock and reset inputs, by index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ports {
    pub(crate) clock: usize,
    pub(crate) reset: Option<usize>,
}

/// A count of edges, and the next entry from it.
#[derive(Clone, Copy)]
struct Count {
    counted: Counted,
    next: usize,
}

impl Count {
    /// Whether the reset rises on a frame of the inputs, and whether the
    /// gate does.
    fn rises(&self, gate: f32, reset: f32) -> (bool, bool) {
        let rises = |now, last| now > GATE_LEVEL && last <= GATE_LEVEL;
        let last = &self.counted;
        (rises(reset, last.reset), rises(gate, last.gate))
    }

    /// Counts one frame of the inputs, as the module does. Returns what
    /// [`Self::rises`] on it.
    fn frame(&mut self, gate: f32, reset: f32) -> (bool, bool) {
        let (restart, rise) = self.rises(gate, reset);
        let c = &mut self.counted;
        if restart {
            c.step = -1;
            c.measured = false;
            c.since = 0;
            self.next = 0;
        }
        if rise {
            if c.measured && c.since > 0 {
                c.interval = c.since;
            }
            c.measured = true;
            c.since = 0;
            c.step += 1;
        }
        c.since = c.since.saturating_add(1);
        (c.gate, c.reset) = (gate, reset);
        (restart, rise)
    }

    /// The step a frame on which the gate rises (and, if `restart`, the
    /// reset) would count, and the next entry from there.
    fn peek(&self, restart: bool) -> (i64, usize) {
        match restart {
            true => (0, 0),
            false => (self.counted.step + 1, self.next),
        }
    }
}

/// The modules a table's entries write, by index; `None` for more than
/// [`TARGETS`].
#[derive(Clone, Copy)]
struct Targets(Option<([usize; TARGETS], usize)>);

impl Targets {
    fn of(table: &dyn BeatTable, host: &impl EdgeHost) -> Self {
        let mut found = ([0; TARGETS], 0);
        for index in 0..table.len() {
            let Some(module) = target_of(table, index, host) else {
                continue;
            };
            if found.0[..found.1].contains(&module) {
                continue;
            }
            if found.1 == TARGETS {
                return Self(None);
            }
            found.0[found.1] = module;
            found.1 += 1;
        }
        Self(Some(found))
    }

    fn may_have(&self, module: usize) -> bool {
        self.0
            .is_none_or(|(found, len)| found[..len].contains(&module))
    }
}

/// Where a table is on its inputs' edges.
struct EdgeCursor {
    ports: Ports,
    plan: u64,
    targets: Targets,
    /// Counted to the segment's start.
    count: Count,
    /// Counted on to frame `reached` for the target being played, if it
    /// splits on this table.
    scan: Count,
    reached: usize,
    live: bool,
}

/// The tables a graph's drain plays on edges, one cursor each, and their
/// ramps. Single-threaded (the audio thread), allocated once on a control
/// thread and never grown.
pub(crate) struct EdgeCursors {
    tables: Tables<EdgeCursor>,
    ramps: EdgeRamps,
}

impl EdgeCursors {
    /// Room for `capacity` tables and their ramps. Allocates: control
    /// thread.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            tables: Tables::new(capacity),
            ramps: EdgeRamps::new(),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Takes `room` for its tables' ramps, when it has more (see
    /// [`EdgeRamps::take_room`]). Allocation- and free-free.
    pub(super) fn take_room(&mut self, room: &mut EdgeRamps) {
        self.ramps.take_room(room);
    }

    /// Whether it plays table `table`.
    pub(crate) fn has(&self, table: usize) -> bool {
        self.tables.has(table)
    }

    /// Starts looking for the graph's tables again, after the modules
    /// changed: those not found by [`Self::prune`] end there.
    pub(crate) fn seek(&mut self) {
        self.tables.seek();
    }

    /// `table` is at `module`, counting edges on `ports`. Returns whether
    /// the drain plays it: with room. One new to it takes up its module's
    /// count. Allocation- and free-free.
    pub(crate) fn found(&mut self, table: &dyn BeatTable, module: usize, ports: Ports) -> bool {
        if let Some(cursor) = self.tables.find(table.id(), module) {
            cursor.ports = ports;
            return true;
        }
        let counted = table.counted();
        let count = Count {
            counted,
            next: played(table, counted.step),
        };
        let cursor = EdgeCursor {
            ports,
            plan: table.plan(),
            targets: Targets(None),
            count,
            scan: count,
            reached: 0,
            live: false,
        };
        self.tables.add(table.id(), module, cursor)
    }

    /// Ends the cursors of tables not found since [`Self::seek`], and
    /// their ramps, freeing their room for tables found after. Allocation-
    /// and free-free.
    pub(crate) fn prune(&mut self) {
        let Self { tables, ramps } = self;
        tables.prune(|table| ramps.end(table, &|_| true));
    }

    /// Prunes again ([`Self::prune`]), then puts the cursors in module
    /// order and finds where their entries and ramps write. Allocation- and
    /// free-free.
    pub(crate) fn sought(&mut self, host: &impl EdgeHost) {
        self.prune();
        let Self { tables, ramps } = self;
        tables.order();
        for playing in tables.iter_mut() {
            let Some(table) = playing.table(host) else {
                ramps.end(playing.table, &|_| true);
                continue;
            };
            playing.cursor.targets = Targets::of(table, host);
            ramps.retarget(playing.table, |index| target_of(table, index, host));
        }
    }

    /// Starts playing the segment for `target`, before it computes.
    pub(crate) fn begin(&mut self, target: usize, host: &impl EdgeHost) {
        let Self { tables, ramps } = self;
        for playing in tables.iter_mut() {
            playing.cursor.live = false;
            let Some(table) = playing.table(host) else {
                continue;
            };
            let Playing { module, cursor, .. } = playing;
            sync(cursor, table, ramps, host);
            cursor.scan = cursor.count;
            cursor.reached = 0;
            cursor.live =
                cursor.targets.may_have(target) && host.splits(*module, cursor.ports, target);
        }
    }

    /// Plays, for `target` (after [`Self::begin`]), what falls due at frame
    /// `frame` of the segment, before it computes that frame: every ramp's
    /// boundary and entry of a table counting an edge there, then its
    /// ramps' values between edges. Returns the next frame something
    /// of it falls due at (the segment's length for none). Allocation-,
    /// free- and lock-free.
    pub(crate) fn play(
        &mut self,
        target: usize,
        frame: usize,
        host: &impl EdgeHost,
        beat_ramps: &mut Ramps,
    ) -> usize {
        let (_, frames) = host.segment();
        let mine = |module: Option<usize>| module == Some(target);
        let mut next = frames;
        let Self { tables, ramps } = self;
        for playing in tables.iter_mut().filter(|playing| playing.cursor.live) {
            let Some(table) = playing.table(host) else {
                continue;
            };
            // Frames counted ahead brought nothing of it: no edge, while
            // it has a ramp here.
            let mut edge = false;
            while playing.cursor.reached <= frame {
                let at = playing.cursor.reached;
                edge = step(playing, table, at, &mine, ramps, beat_ramps, host);
                playing.cursor.reached += 1;
            }
            if !edge {
                let ahead = (playing.cursor.reached - frame) as u32;
                let since = playing.cursor.scan.counted.since.saturating_sub(ahead);
                between(playing, table, frame, since, &mine, ramps, host);
            }
            // Counts on, up to the next frame something of it is due at.
            while playing.cursor.reached < frames {
                if due(playing, table, playing.cursor.reached, &mine, ramps, host) {
                    next = next.min(playing.cursor.reached);
                    break;
                }
                let at = playing.cursor.reached;
                step(playing, table, at, &mine, ramps, beat_ramps, host);
                playing.cursor.reached += 1;
            }
        }
        next
    }

    /// Counts the segment's edges for every table, at its end: plays, late,
    /// what falls due on targets not split on them, and keeps the count.
    /// Allocation-, free- and lock-free.
    pub(crate) fn commit(&mut self, host: &impl EdgeHost, beat_ramps: &mut Ramps) {
        let (_, frames) = host.segment();
        let Self { tables, ramps } = self;
        for playing in tables.iter_mut() {
            let Some(table) = playing.table(host) else {
                continue;
            };
            let cursor = &mut playing.cursor;
            sync(cursor, table, ramps, host);
            cursor.scan = cursor.count;
            let (module, ports) = (playing.module, cursor.ports);
            let late = |target: Option<usize>| {
                !target.is_some_and(|target| host.splits(module, ports, target))
            };
            for at in 0..frames {
                step(playing, table, at, &late, ramps, beat_ramps, host);
            }
            let since = playing.cursor.scan.counted.since;
            between(playing, table, frames, since, &late, ramps, host);
            playing.cursor.count = playing.cursor.scan;
        }
    }
}

/// The installed module entry `index` of `table` writes.
fn target_of(table: &dyn BeatTable, index: usize, host: &impl EdgeHost) -> Option<usize> {
    host.module_index(table.target_module(index)?)
}

/// Whether a count at step `step` (-1 before the first edge) has reached
/// an entry at step `at`, compared whole: one too far to count never is.
fn reached(at: u64, step: i64) -> bool {
    u64::try_from(step).is_ok_and(|step| at <= step)
}

/// The index of `table`'s first entry after step `step`.
fn played(table: &dyn BeatTable, step: i64) -> usize {
    let mut next = 0;
    while table
        .entry(next)
        .is_some_and(|entry| reached(entry.step, step))
    {
        next += 1;
    }
    next
}

/// Follows another plan of `table`: entries at or before the step counted
/// have had their edge, and the old plan's ramps end.
fn sync(
    cursor: &mut EdgeCursor,
    table: &dyn BeatTable,
    ramps: &mut EdgeRamps,
    host: &impl EdgeHost,
) {
    if table.plan() == cursor.plan {
        return;
    }
    cursor.plan = table.plan();
    cursor.count.next = played(table, cursor.count.counted.step);
    cursor.targets = Targets::of(table, host);
    ramps.end(table.id(), &|_| true);
}

/// What the table's clock and reset inputs read at frame `at` of the
/// segment.
#[inline]
fn inputs(playing: &Playing<EdgeCursor>, at: usize, host: &impl EdgeHost) -> (f32, f32) {
    let ports = playing.cursor.ports;
    let gate = host.input(playing.module, Some(ports.clock), at);
    (gate, host.input(playing.module, ports.reset, at))
}

/// Whether frame `at` brings something of `mine` due: an edge or restart
/// while the table has a ramp on it, or an edge bringing its entry.
fn due(
    playing: &Playing<EdgeCursor>,
    table: &dyn BeatTable,
    at: usize,
    mine: &impl Fn(Option<usize>) -> bool,
    ramps: &EdgeRamps,
    host: &impl EdgeHost,
) -> bool {
    let (gate, reset) = inputs(playing, at, host);
    let scan = &playing.cursor.scan;
    let (restart, rise) = scan.rises(gate, reset);
    if (rise || restart) && ramps.any(playing.table, mine) {
        return true;
    }
    if !rise {
        return false;
    }
    let (step, mut next) = scan.peek(restart);
    while table
        .entry(next)
        .is_some_and(|entry| reached(entry.step, step))
    {
        if mine(target_of(table, next, host)) {
            return true;
        }
        next += 1;
    }
    false
}

/// Counts frame `at` of the segment for the table `playing`, playing what
/// falls due there on targets `mine` takes. Returns whether an edge rose.
fn step(
    playing: &mut Playing<EdgeCursor>,
    table: &dyn BeatTable,
    at: usize,
    mine: &impl Fn(Option<usize>) -> bool,
    ramps: &mut EdgeRamps,
    beat_ramps: &mut Ramps,
    host: &impl EdgeHost,
) -> bool {
    let (gate, reset) = inputs(playing, at, host);
    let (id, scan) = (playing.table, &mut playing.cursor.scan);
    let (restart, rise) = scan.frame(gate, reset);
    if restart {
        ramps.end(id, mine);
    }
    if !rise {
        return false;
    }
    let (start, _) = host.segment();
    // Weighed against a higher tier's write as of its own sample.
    let _scope = FrameScope::enter(start + at as u64);
    // The ramps under way reach their boundary first, exactly.
    ramps.edge(id, table, mine);
    let step = scan.counted.step;
    while let Some(entry) = table.entry(scan.next) {
        if !reached(entry.step, step) {
            break;
        }
        let index = scan.next;
        scan.next += 1;
        let target = target_of(table, index, host);
        if !mine(target) {
            continue;
        }
        // A newer change supersedes the table's ramp on its control, and
        // the drain's ramps in beats there.
        ramps.supersede(id, table, entry);
        beat_ramps.supersede_entry(&entry.target, host);
        entry.target.begin(0);
        if !ramps.start(id, index, target, entry, beat_ramps) {
            entry.target.write(entry.value);
        }
    }
    true
}

/// Writes, at frame `at` of the segment, the value of each of the table's
/// ramps on targets `mine` takes, `since` samples after the last edge.
fn between(
    playing: &Playing<EdgeCursor>,
    table: &dyn BeatTable,
    at: usize,
    since: u32,
    mine: &impl Fn(Option<usize>) -> bool,
    ramps: &mut EdgeRamps,
    host: &impl EdgeHost,
) {
    let (start, _) = host.segment();
    let _scope = FrameScope::enter(start + at as u64);
    let counted = &playing.cursor.scan.counted;
    ramps.between(playing.table, table, counted, since, mine);
}

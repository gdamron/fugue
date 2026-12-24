//! Tables played on rising edges, over scripted gate and reset inputs:
//! what counts as an edge, the frame each entry is written before, targets
//! taking theirs late, resets and new plans, ramps, and room.

use super::*;
use crate::control_request::automation::Automation;
use crate::control_request::ramps::Ramps;
use crate::control_request::table::{Counted, TableEntry};
use crate::test_support::table::{entry, number, TestTable};

/// The segment's length.
const FRAMES: usize = 8;

/// The module the table is on.
const PLAYER: usize = 90;

/// The first target that is not split on the table's edges.
const LATE: usize = 50;

const PORTS: Ports = Ports {
    clock: 0,
    reset: Some(1),
};

/// A module playing `table`, its inputs as scripted over one segment.
/// A target is named by its index.
struct Script {
    table: TestTable,
    start: u64,
    gate: [f32; FRAMES],
    reset: [f32; FRAMES],
}

impl Script {
    /// A table of `entries`, each writing the module named beside it.
    fn new(entries: Vec<(usize, TableEntry)>) -> Self {
        let (modules, entries) = entries
            .into_iter()
            .map(|(module, entry)| (module.to_string(), entry))
            .unzip();
        let mut table = TestTable::new(1, entries);
        table.modules = modules;
        Self {
            table,
            start: 0,
            gate: [0.0; FRAMES],
            reset: [0.0; FRAMES],
        }
    }
}

impl BeatHost for Script {
    fn timeline(&self, _module_idx: usize) -> Option<&dyn Timeline> {
        None
    }

    fn latch(&mut self, _module_idx: usize) {}

    fn current(&mut self, _target: &ControlTarget) -> Option<f32> {
        None
    }

    fn kept(&self, _target: &ControlTarget, _standing: Standing) -> bool {
        false
    }

    fn overlaps(&self, _a: &ControlTarget, _b: &ControlTarget) -> bool {
        false
    }

    fn table(&self, module_idx: usize) -> Option<&dyn BeatTable> {
        (module_idx == PLAYER).then_some(&self.table as &dyn BeatTable)
    }

    fn apply(
        &mut self,
        _target: &ControlTarget,
        _standing: Option<Standing>,
        _value: RequestValue,
        _outcomes: &mut Outcomes,
    ) -> Result<(), Outcome> {
        unreachable!("no request waits")
    }
}

impl EdgeHost for Script {
    fn segment(&self) -> (u64, usize) {
        (self.start, FRAMES)
    }

    fn input(&self, _module: usize, port: Option<usize>, frame: usize) -> f32 {
        match port {
            Some(0) => self.gate[frame],
            Some(_) => self.reset[frame],
            None => 0.0,
        }
    }

    fn splits(&self, _module: usize, _ports: Ports, target: usize) -> bool {
        target < LATE
    }

    fn module_index(&self, id: &str) -> Option<usize> {
        id.parse().ok()
    }
}

/// A drain playing a script's table.
struct Drain {
    edges: EdgeCursors,
    ramps: Ramps,
}

impl Drain {
    fn new(host: &Script) -> Self {
        let mut edges = EdgeCursors::new(1);
        assert!(edges.found(&host.table, PLAYER, PORTS));
        edges.sought(host);
        Self {
            edges,
            ramps: Ramps::new(4),
        }
    }

    /// Plays a segment of `gate` and `reset`, each a level a frame, for
    /// module `target`, and returns what `control` holds at each frame as
    /// that module computes it.
    fn segment(
        &mut self,
        host: &mut Script,
        gate: [f32; FRAMES],
        reset: [f32; FRAMES],
        target: usize,
        control: &Automation,
    ) -> [f32; FRAMES] {
        (host.gate, host.reset) = (gate, reset);
        let mut heard = [0.0; FRAMES];
        self.edges.begin(target, host);
        let mut from = 0;
        while from < FRAMES {
            let to = self.edges.play(target, from, host, &mut self.ramps);
            heard[from..to].fill(control.current().unwrap());
            from = to;
        }
        self.edges.commit(host, &mut self.ramps);
        host.start += FRAMES as u64;
        heard
    }
}

const LOW: [f32; FRAMES] = [0.0; FRAMES];

/// High on `frames` alone.
fn high<const N: usize>(frames: [usize; N]) -> [f32; FRAMES] {
    let mut levels = LOW;
    for frame in frames {
        levels[frame] = 1.0;
    }
    levels
}

#[test]
fn each_entry_is_written_just_before_the_frame_of_its_edge() {
    let level = number(0.0);
    let mut host = Script::new(vec![
        (0, entry(0, 0, 0.25, &level)),
        (0, entry(2, 0, 0.5, &level)),
        (0, entry(3, 0, 0.75, &level)),
    ]);
    let mut drain = Drain::new(&host);
    let heard = drain.segment(&mut host, high([1, 3, 6]), LOW, 0, &level);
    assert_eq!(heard, [0.0, 0.25, 0.25, 0.25, 0.25, 0.25, 0.5, 0.5]);
    // The count carries on into the next segment, an edge on its first
    // frame included.
    let heard = drain.segment(&mut host, high([0]), LOW, 0, &level);
    assert_eq!(heard, [0.75; FRAMES]);
}

#[test]
fn an_edge_is_a_rise_past_half_and_a_held_gate_is_one_edge() {
    let level = number(0.0);
    let mut host = Script::new(vec![
        (0, entry(0, 0, 0.25, &level)),
        (0, entry(1, 0, 0.5, &level)),
    ]);
    let mut drain = Drain::new(&host);
    let gate = [0.0, 0.5, 0.5, 0.6, 0.9, 1.0, 1.0, 1.0];
    let heard = drain.segment(&mut host, gate, LOW, 0, &level);
    assert_eq!(heard, [0.0, 0.0, 0.0, 0.25, 0.25, 0.25, 0.25, 0.25]);
    // Still held into the next segment, then down to exactly half and up.
    let gate = [1.0, 1.0, 0.5, 0.5, 1.0, 1.0, 1.0, 1.0];
    let heard = drain.segment(&mut host, gate, LOW, 0, &level);
    assert_eq!(heard, [0.25, 0.25, 0.25, 0.25, 0.5, 0.5, 0.5, 0.5]);
}

#[test]
fn a_reset_makes_the_next_edge_step_0_the_one_on_its_own_frame_included() {
    let level = number(0.0);
    let entries = || {
        vec![
            (0, entry(0, 0, 0.25, &level)),
            (0, entry(1, 0, 0.5, &level)),
        ]
    };
    let mut host = Script::new(entries());
    let mut drain = Drain::new(&host);
    let gate = high([0, 2, 5]);
    let heard = drain.segment(&mut host, gate, high([5]), 0, &level);
    assert_eq!(heard, [0.25, 0.25, 0.5, 0.5, 0.5, 0.25, 0.25, 0.25]);

    let mut host = Script::new(entries());
    let mut drain = Drain::new(&host);
    let heard = drain.segment(&mut host, gate, high([3]), 0, &level);
    assert_eq!(heard, [0.25, 0.25, 0.5, 0.5, 0.5, 0.25, 0.25, 0.25]);
}

#[test]
fn a_target_not_split_on_the_edges_takes_its_entries_at_the_segment_s_end() {
    let (split, late) = (number(0.0), number(0.0));
    let mut host = Script::new(vec![
        (0, entry(0, 0, 0.25, &split)),
        (LATE, entry(0, 0, 0.5, &late)),
    ]);
    let mut drain = Drain::new(&host);
    let heard = drain.segment(&mut host, high([2]), LOW, LATE, &late);
    assert_eq!(heard, [0.0; FRAMES]);
    assert_eq!(late.current(), Some(0.5));
    // The split target did not compute, so its entry is not played late.
    assert_eq!(split.current(), Some(0.0));
}

#[test]
fn a_table_writing_more_modules_than_a_cursor_remembers_plays_them_all() {
    let levels: Vec<Automation> = (0..12).map(|_| number(0.0)).collect();
    let entries = levels.iter().enumerate();
    let mut host = Script::new(
        entries
            .map(|(module, level)| (module, entry(0, 0, 0.5, level)))
            .collect(),
    );
    let mut drain = Drain::new(&host);
    host.gate = high([3]);
    for (module, level) in levels.iter().enumerate() {
        drain.edges.begin(module, &host);
        assert_eq!(drain.edges.play(module, 0, &host, &mut drain.ramps), 3);
        assert_eq!(level.current(), Some(0.0), "module {module}");
        assert_eq!(drain.edges.play(module, 3, &host, &mut drain.ramps), FRAMES);
        assert_eq!(level.current(), Some(0.5), "module {module}");
    }
}

#[test]
fn a_ramp_is_exact_on_each_edge_and_moves_on_between_them() {
    let level = number(0.0);
    let mut host = Script::new(vec![(0, entry(1, 2, 1.0, &level))]);
    let mut drain = Drain::new(&host);
    // An edge every 4 samples: the ramp starts on the second.
    let gate = high([0, 4]);
    drain.segment(&mut host, gate, LOW, 0, &level);
    let heard = drain.segment(&mut host, gate, LOW, 0, &level);
    assert_eq!((heard[0], heard[4]), (0.5, 1.0));
    assert_eq!(heard[7], 1.0);

    // Half way through a step, a segment starting there writes half of it.
    let level = number(0.0);
    let mut host = Script::new(vec![(0, entry(1, 2, 1.0, &level))]);
    let mut drain = Drain::new(&host);
    drain.segment(&mut host, high([2, 6]), LOW, 0, &level);
    let heard = drain.segment(&mut host, high([2, 6]), LOW, 0, &level);
    assert_eq!((heard[0], heard[2], heard[6]), (0.25, 0.5, 1.0));
}

#[test]
fn a_reset_ends_a_ramp_where_it_stands() {
    let level = number(0.0);
    let mut host = Script::new(vec![(0, entry(0, 4, 1.0, &level))]);
    let mut drain = Drain::new(&host);
    let heard = drain.segment(&mut host, high([0, 4]), high([6]), 0, &level);
    assert_eq!((heard[4], heard[7]), (0.25, 0.25));
    let heard = drain.segment(&mut host, LOW, LOW, 0, &level);
    assert_eq!(heard, [0.25; FRAMES]);
}

#[test]
fn another_plan_plays_on_from_the_step_counted() {
    let level = number(0.0);
    let mut host = Script::new(vec![(0, entry(0, 0, 0.25, &level))]);
    let mut drain = Drain::new(&host);
    drain.segment(&mut host, high([0, 2]), LOW, 0, &level);
    host.table.plan += 1;
    host.table.entries = vec![entry(1, 0, 0.5, &level), entry(2, 0, 0.75, &level)];
    host.table.modules = vec!["0".into(), "0".into()];
    // Step 1 has had its edge; step 2's is on frame 3.
    let heard = drain.segment(&mut host, high([3]), LOW, 0, &level);
    assert_eq!(heard, [0.25, 0.25, 0.25, 0.75, 0.75, 0.75, 0.75, 0.75]);
}

#[test]
fn a_table_found_mid_play_takes_up_its_module_s_count() {
    let level = number(0.0);
    let mut host = Script::new(vec![
        (0, entry(4, 0, 0.25, &level)),
        (0, entry(5, 0, 0.5, &level)),
    ]);
    // In step 4, its gate still high.
    host.table.counted = Counted {
        step: 4,
        gate: 1.0,
        ..Counted::default()
    };
    let mut drain = Drain::new(&host);
    let heard = drain.segment(&mut host, high([0, 1, 5]), LOW, 0, &level);
    assert_eq!(heard, [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5]);
}

#[test]
fn a_table_past_the_room_waits_until_one_goes() {
    let host = Script::new(Vec::new());
    let mut drain = Drain::new(&host);
    let other = TestTable::new(2, Vec::new());
    assert!(!drain.edges.found(&other, PLAYER, PORTS));
    // Found again, the first keeps its room; not found, it leaves it.
    drain.edges.seek();
    assert!(drain.edges.found(&host.table, PLAYER, PORTS));
    drain.edges.prune();
    assert!(!drain.edges.found(&other, PLAYER, PORTS));
    drain.edges.seek();
    drain.edges.prune();
    assert!(drain.edges.is_empty());
    assert!(drain.edges.found(&other, PLAYER, PORTS));
}

#[test]
fn playing_neither_allocates_nor_frees() {
    let (split, late) = (number(0.0), number(0.0));
    let mut host = Script::new(vec![
        (0, entry(0, 2, 1.0, &split)),
        (LATE, entry(0, 2, 1.0, &late)),
        (0, entry(3, 0, 0.5, &split)),
    ]);
    let mut drain = Drain::new(&host);
    let ((), allocs, frees) = allocator_events(|| {
        for reset in [LOW, LOW, high([3])] {
            drain.segment(&mut host, high([0, 4]), reset, 0, &split);
        }
    });
    assert_eq!((allocs, frees), (0, 0));
}

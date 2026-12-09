//! A development instance retires the tail of a module that rings down once
//! nobody can hear it, and then rests: test-only module types (see
//! `crate::test_support::ringer` and `crate::test_support::rester`) say
//! what retiring asks of them.

use serde_json::{json, Value};

use super::rest_tests::{biggest_difference, piece, rester, voice, BLOCK, RATE};
use crate::test_support::rester::ResterFactory;
use crate::test_support::ringer::RingerFactory;
use crate::{Invention, ModuleRegistry, RenderEngine};

/// One strike every 24,000 frames (see `rest_tests::piece`).
const CYCLE: usize = 24_000;
/// The frame each strike's gate falls on, after it opened.
const FALLS: usize = 1_500;
/// The ringer's level falls by this every frame: 80 dB in 9,206 frames.
const DECAY: f32 = 0.999;

/// How a render was set.
#[derive(Clone, Copy)]
struct Run {
    resting: bool,
    retiring: bool,
    threshold: Option<f32>,
}

const ON: Run = Run {
    resting: true,
    retiring: true,
    threshold: None,
};
const OFF: Run = Run {
    retiring: false,
    ..ON
};

/// What a render played, and per block: tails retired so far, and
/// instances resting.
struct Played {
    out: Vec<f32>,
    retired: Vec<u64>,
    resting: Vec<usize>,
}

impl Played {
    /// The end of the first block by which `count` tails had retired, in
    /// frames.
    fn retired_by(&self, count: u64) -> Option<usize> {
        let block = self.retired.iter().position(|&n| n >= count)?;
        Some((block + 1) * BLOCK)
    }
}

fn render(piece: &Invention, run: Run, blocks: usize) -> Played {
    let mut registry = ModuleRegistry::default();
    registry.register(ResterFactory);
    registry.register(RingerFactory);
    let mut engine = RenderEngine::new(RATE);
    engine.set_resting(run.resting);
    engine.set_retiring(run.retiring);
    if let Some(decibels) = run.threshold {
        engine.set_retire_threshold(decibels);
    }
    engine.load_with(piece.clone(), registry).unwrap();
    engine.set_block_size(BLOCK);
    let mut played = Played {
        out: Vec::new(),
        retired: Vec::new(),
        resting: Vec::new(),
    };
    let mut block = [0.0f32; BLOCK * 2];
    for _ in 0..blocks {
        engine.render_interleaved(&mut block).unwrap();
        played.out.extend(block.iter().step_by(2));
        played.retired.push(engine.tails_retired());
        played.resting.push(engine.resting_instances());
    }
    played
}

fn ringer(id: &str, config: Value) -> Value {
    json!({ "id": id, "type": "ringer", "config": config })
}

/// A voice whose gate strikes a ringer of `config`, played as it rings.
fn rung(config: Value) -> Invention {
    let modules = json!([rester("g", "gate"), ringer("out", config)]);
    let connections = json!([{ "from": "g", "from_port": "out", "to": "out", "to_port": "in" }]);
    piece(voice(modules, connections, Some("g")), json!([]))
}

/// Blocks in `strikes` strikes.
fn blocks(strikes: usize) -> usize {
    strikes * CYCLE / BLOCK
}

/// A ringing voice retires each strike's tail once it is 80 dB under its
/// peak and has stayed there for its hold, then rests until the next
/// strike. What it plays differs only by the tail it cut. With retiring
/// off, or resting off, nothing retires.
#[test]
fn a_ringing_voice_retires_each_tail_then_rests() {
    let piece = rung(json!({ "decay": DECAY, "hold": 2400 }));
    let on = render(&piece, ON, blocks(4));
    let off = render(&piece, OFF, blocks(4));
    assert_eq!(on.retired.last(), Some(&4), "one tail a strike");
    let first = on.retired_by(1).unwrap();
    // 80 dB under at 9,206 frames after the gate falls, then the hold.
    assert!(
        (FALLS + 9_206 + 2_400..FALLS + 9_206 + 2_400 + 2 * BLOCK).contains(&first),
        "first retired by frame {first}"
    );
    assert!(on.resting.iter().any(|&n| n > 0), "it rests");
    assert!(
        off.resting.iter().all(|&n| n == 0),
        "the tail outlasts a cycle"
    );
    assert!(off.retired.iter().all(|&n| n == 0));
    let difference = biggest_difference(&on.out, &off.out);
    assert!(
        difference > 0.0 && difference <= 1.0e-4,
        "differs by {difference}"
    );

    let resting_off = Run {
        resting: false,
        ..ON
    };
    let played = render(&piece, resting_off, blocks(4));
    assert!(
        played.retired.iter().all(|&n| n == 0),
        "retiring needs resting"
    );
    assert_eq!(played.out, off.out);
}

/// A retire decided just before resting is turned off is called off: a
/// strike played with resting off, its tail is weighed afresh once resting
/// is back on.
#[test]
fn turning_resting_off_calls_off_a_retire_decided_before() {
    let piece = rung(json!({ "decay": DECAY, "hold": 2400 }));
    let first = render(&piece, ON, blocks(1)).retired_by(1).unwrap() / BLOCK;
    let mut registry = ModuleRegistry::default();
    registry.register(ResterFactory);
    registry.register(RingerFactory);
    let mut engine = RenderEngine::new(RATE);
    engine.load_with(piece, registry).unwrap();
    engine.set_block_size(BLOCK);
    let mut block = [0.0f32; BLOCK * 2];
    // Up to the block that decides the first retire.
    for _ in 0..first - 1 {
        engine.render_interleaved(&mut block).unwrap();
    }
    let mut played = (first - 1) * BLOCK;
    assert_eq!(engine.tails_retired(), 0);
    engine.set_resting(false);
    // Through the next strike, until its gate has fallen.
    while played < CYCLE + FALLS + BLOCK {
        engine.render_interleaved(&mut block).unwrap();
        played += BLOCK;
    }
    engine.set_resting(true);
    // The new tail is far above the threshold: nothing retires until it
    // has fallen 80 dB and held there.
    for _ in 0..(9_206 / BLOCK) {
        engine.render_interleaved(&mut block).unwrap();
        assert_eq!(engine.tails_retired(), 0, "the new tail is cut");
    }
}

/// A tail retires at the threshold the engine is given.
#[test]
fn the_threshold_sets_how_far_a_tail_falls() {
    let piece = rung(json!({ "decay": DECAY, "hold": 2400 }));
    let at = |decibels| {
        let run = Run {
            threshold: Some(decibels),
            ..ON
        };
        render(&piece, run, blocks(1)).retired_by(1).unwrap()
    };
    let (sixty, eighty) = (at(60.0), at(80.0));
    // 60 dB under at 6,905 frames after the gate falls.
    assert!(
        (FALLS + 6_905 + 2_400..FALLS + 6_905 + 2_400 + 2 * BLOCK).contains(&sixty),
        "60 dB retired by frame {sixty}"
    );
    assert!(sixty < eighty);
}

/// A tail must stay quiet for its whole hold before it retires.
#[test]
fn a_tail_retires_only_after_its_hold() {
    let short = render(&rung(json!({ "decay": DECAY, "hold": 0 })), ON, blocks(1));
    let long = render(
        &rung(json!({ "decay": DECAY, "hold": 9_600 })),
        ON,
        blocks(1),
    );
    let (short, long) = (short.retired_by(1).unwrap(), long.retired_by(1).unwrap());
    let later = long - short;
    assert!(
        (9_600 - BLOCK..=9_600 + BLOCK).contains(&later),
        "the hold, to a block: {later}"
    );
    let never = rung(json!({ "decay": DECAY, "hold": 1.0e12 }));
    let played = render(&never, ON, blocks(3));
    assert!(played.retired.iter().all(|&n| n == 0));
    assert_eq!(played.out, render(&never, OFF, blocks(3)).out);
}

/// A tail that cannot be cleared keeps its voice ringing, as with
/// retiring off.
#[test]
fn a_tail_that_cannot_be_cleared_is_never_retired() {
    let piece = rung(json!({ "decay": DECAY, "clearable": false }));
    let on = render(&piece, ON, blocks(3));
    assert!(on.retired.iter().all(|&n| n == 0));
    assert_eq!(on.out, render(&piece, OFF, blocks(3)).out);
}

/// A voice holding a module that never rests is never retired: clearing
/// the tail would not let it rest.
#[test]
fn a_voice_that_would_not_rest_is_never_retired() {
    let modules = json!([
        rester("g", "gate"),
        ringer("out", json!({ "decay": DECAY })),
        rester("p", "plain")
    ]);
    let connections = json!([
        { "from": "g", "from_port": "out", "to": "out", "to_port": "in" },
        { "from": "g", "from_port": "out", "to": "p", "to_port": "in" }
    ]);
    let piece = piece(voice(modules, connections, Some("g")), json!([]));
    let on = render(&piece, ON, blocks(3));
    assert!(on.retired.iter().all(|&n| n == 0));
    assert_eq!(on.out, render(&piece, OFF, blocks(3)).out);
}

/// A ringer whose output is silenced by a gate that closes with the note
/// is judged by its own level, not the voice's silent output: it retires
/// only once it has itself fallen 80 dB under its peak.
#[test]
fn a_hidden_tail_waits_for_its_own_level() {
    let modules = json!([
        rester("g", "gate"),
        ringer("r", json!({ "decay": DECAY, "hold": 0 })),
        rester("out", "times")
    ]);
    let connections = json!([
        { "from": "g", "from_port": "out", "to": "r", "to_port": "in" },
        { "from": "r", "from_port": "out", "to": "out", "to_port": "a" },
        { "from": "g", "from_port": "out", "to": "out", "to_port": "b" }
    ]);
    let piece = piece(voice(modules, connections, Some("g")), json!([]));
    let on = render(&piece, ON, blocks(3));
    let first = on.retired_by(1).expect("it retires once quiet");
    assert!(first >= FALLS + 9_206, "retired by frame {first}");
    assert_eq!(on.out, render(&piece, OFF, blocks(3)).out);
}
